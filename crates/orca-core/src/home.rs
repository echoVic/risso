//! The one place that decides where Risso keeps its own files.
//!
//! The home holds configuration, folder trust, credentials, sessions, task
//! sessions, goals, memory and caches. [`orca_home`] uses the per-thread
//! override first, then `RISSO_HOME`, then `ORCA_HOME`. By default it uses
//! `~/.risso` when it carries a Risso home marker, `~/.orca` while it is a
//! real directory otherwise, and `~/.risso` for a fresh account. An external
//! `~/.orca` symlink also counts unless it is the compatibility link to
//! `~/.risso`. Project-local
//! files never influence it.
//!
//! When there is no override or environment setting, test runs use a
//! process-private temporary home. These homes live in `<temp dir>/orca-th`,
//! and each process that creates one there removes those last changed more
//! than a day ago. This applies in this crate's own `cfg(test)` and in builds
//! with `test-utils` while running under cargo or nextest.

use std::cell::RefCell;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use orca_platform::fs::{AtomicWritePolicy, atomic_write_private};

/// The marker written into a home created by Risso.
pub const HOME_MARKER_FILE: &str = ".risso-home";
/// The marker written after an Orca home has been migrated.
pub const MARKER_FILE: &str = "migrated-from-orca.json";

/// The environment variable that names the Risso home. `ORCA_HOME` is still
/// read when it is unset.
pub const RISSO_HOME_ENV: &str = "RISSO_HOME";

/// The environment variable that names the Orca home.
pub const ORCA_HOME_ENV: &str = "ORCA_HOME";

// Test-support override machinery. The orca-runtime test harness installs
// per-thread home overrides here instead of mutating the environment (the
// process-wide `ORCA_HOME` stays on the isolated test home), so a test and the
// hosts it spawns resolve a private home while every other test keeps
// resolving the process-wide one. Production code never installs these.
thread_local! {
    static TEST_ORCA_HOME: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static HOST_ORCA_HOME: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

#[doc(hidden)]
pub fn install_test_orca_home(home: Option<PathBuf>) {
    TEST_ORCA_HOME.with(|cell| *cell.borrow_mut() = home);
}

#[doc(hidden)]
pub fn install_host_orca_home(home: Option<PathBuf>) {
    HOST_ORCA_HOME.with(|cell| *cell.borrow_mut() = home);
}

#[doc(hidden)]
pub fn current_test_orca_home() -> Option<PathBuf> {
    TEST_ORCA_HOME.with(|cell| cell.borrow().clone())
}

/// The effective per-thread override (host override first, then test
/// override), as consulted by [`orca_home`] and the orca-runtime test harness.
#[doc(hidden)]
pub fn current_orca_home_override() -> Option<PathBuf> {
    HOST_ORCA_HOME
        .with(|cell| cell.borrow().clone())
        .or_else(current_test_orca_home)
}

/// Resolve the user-owned home without creating it. Use the per-thread
/// override, the environment, then the account default. Test runs use the
/// process's temporary home as their fallback.
pub fn orca_home() -> Option<PathBuf> {
    current_orca_home_override()
        .or_else(home_from_environment)
        .or_else(default_orca_home)
}

/// Resolve the explicit home override. A set, blank `RISSO_HOME` wins over
/// `ORCA_HOME` and means that no override is active.
pub fn home_override_with(
    get: impl Fn(&str) -> Option<OsString>,
) -> Option<(&'static str, PathBuf)> {
    let (name, value) = get(RISSO_HOME_ENV)
        .map(|value| (RISSO_HOME_ENV, value))
        .or_else(|| get(ORCA_HOME_ENV).map(|value| (ORCA_HOME_ENV, value)))?;
    value
        .to_str()
        .is_none_or(|text| !text.trim().is_empty())
        .then(|| (name, PathBuf::from(value)))
}

fn home_from_environment() -> Option<PathBuf> {
    home_override_with(|name| std::env::var_os(name)).map(|(_, path)| path)
}

/// Resolve the default home. A Risso marker is required before `~/.risso`
/// takes precedence. A symlinked `~/.risso` counts when its target is a
/// marked directory. `~/.orca` counts when it resolves to a directory, except
/// for the compatibility link that resolves to the selected Risso home.
pub fn default_home_in(account_home: &Path) -> PathBuf {
    let current = account_home.join(crate::brand::HOME_DIR_NAME);
    let legacy = account_home.join(crate::brand::LEGACY_HOME_DIR_NAME);
    if is_risso_home(&current) {
        current
    } else if is_external_legacy_home(&legacy, &current) {
        legacy
    } else {
        current
    }
}

/// Whether `~/.orca` is a user-owned home link rather than Risso's
/// compatibility link. Broken links and links to files do not count.
pub fn is_external_legacy_home(legacy: &Path, current: &Path) -> bool {
    let Ok(metadata) = legacy.symlink_metadata() else {
        return false;
    };
    if metadata.file_type().is_symlink() {
        let Ok(target) = legacy.canonicalize() else {
            return false;
        };
        let Ok(current_target) = current.canonicalize() else {
            return target.is_dir();
        };
        return target.is_dir() && target != current_target;
    }
    metadata.is_dir()
}

/// Whether a path is a marked Risso home. Broken links and files do not count.
pub fn is_risso_home(path: &Path) -> bool {
    path.is_dir() && (path.join(HOME_MARKER_FILE).is_file() || path.join(MARKER_FILE).is_file())
}

/// Claim a fresh default home for Risso. This is intentionally idempotent.
pub fn claim_startup_home() -> std::io::Result<()> {
    #[cfg(any(test, feature = "test-utils"))]
    if cfg!(test) || std::env::var_os(CARGO_MANIFEST_DIR_ENV).is_some() {
        return Ok(());
    }
    if current_orca_home_override().is_none()
        && let Some(account) = dirs::home_dir()
    {
        claim_default_home_in(&account, |name| std::env::var_os(name))?;
    }
    Ok(())
}

fn claim_default_home_in(
    account_home: &Path,
    env: impl Fn(&str) -> Option<OsString>,
) -> std::io::Result<bool> {
    if home_override_with(env).is_some() {
        return Ok(false);
    }
    let home = account_home.join(crate::brand::HOME_DIR_NAME);
    if default_home_in(account_home) != home || is_risso_home(&home) {
        return Ok(false);
    }
    std::fs::create_dir_all(&home)?;
    atomic_write_private(
        &home.join(HOME_MARKER_FILE),
        b"",
        AtomicWritePolicy::ReplaceDestination,
    )
    .map_err(std::io::Error::other)?;
    Ok(true)
}

#[cfg(not(any(test, feature = "test-utils")))]
fn user_default_home() -> Option<PathBuf> {
    dirs::home_dir().map(|account| default_home_in(&account))
}

/// Resolve the user-level `.agents` directory for skill discovery. Test runs use
/// their scoped Orca home or a process-private fallback instead of the account home.
pub fn user_agents_home() -> Option<PathBuf> {
    #[cfg(any(test, feature = "test-utils"))]
    if cfg!(test) || std::env::var_os(CARGO_MANIFEST_DIR_ENV).is_some() {
        return Some(
            current_orca_home_override()
                .unwrap_or_else(|| process_temp_home().to_path_buf())
                .join(".agents"),
        );
    }
    dirs::home_dir().map(|home| home.join(".agents"))
}

#[cfg(not(any(test, feature = "test-utils")))]
fn default_orca_home() -> Option<PathBuf> {
    user_default_home()
}

/// orca-core's own unit tests always get the process's temporary home.
#[cfg(test)]
fn default_orca_home() -> Option<PathBuf> {
    Some(adopt_process_temp_home())
}

#[cfg(all(feature = "test-utils", not(test)))]
fn default_orca_home() -> Option<PathBuf> {
    test_utils_default_home(dirs::home_dir().as_deref())
}

/// Set by cargo and nextest for every test process they launch, and inherited
/// by whatever those processes spawn.
#[cfg(any(test, feature = "test-utils"))]
const CARGO_MANIFEST_DIR_ENV: &str = "CARGO_MANIFEST_DIR";

/// Clears an inherited `RISSO_HOME` for an in-process test that temporarily
/// sets `ORCA_HOME`, restoring the caller's environment when dropped.
#[cfg(any(test, feature = "test-utils"))]
#[doc(hidden)]
pub struct TestRissoHomeGuard {
    original: Option<std::ffi::OsString>,
}

#[cfg(any(test, feature = "test-utils"))]
impl TestRissoHomeGuard {
    pub fn clear() -> Self {
        let original = std::env::var_os(RISSO_HOME_ENV);
        unsafe { std::env::remove_var(RISSO_HOME_ENV) };
        Self { original }
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl Drop for TestRissoHomeGuard {
    fn drop(&mut self) {
        unsafe {
            match self.original.take() {
                Some(value) => std::env::set_var(RISSO_HOME_ENV, value),
                None => std::env::remove_var(RISSO_HOME_ENV),
            }
        }
    }
}

/// What a `test-utils` build falls back to when nothing names a home: the
/// process's temporary home, but only while cargo or nextest is running it.
///
/// Dev-dependencies switch the feature on, so the `orca` binary that the
/// integration tests run carries the fallback and stays in `target/` after
/// `cargo test`. Whoever starts that binary from a terminal must still get the
/// account default: a fresh temporary home on every run would hide their
/// config, API key and first-run acknowledgement. `CARGO_MANIFEST_DIR` marks a
/// test run (it reaches the test processes and the `orca` they spawn) and is
/// absent in a terminal. This only resolves a path in the user's home; it
/// creates and writes nothing there.
#[cfg(any(test, feature = "test-utils"))]
fn test_utils_default_home(account_home: Option<&Path>) -> Option<PathBuf> {
    if std::env::var_os(CARGO_MANIFEST_DIR_ENV).is_some() {
        Some(adopt_process_temp_home())
    } else {
        account_home.map(default_home_in)
    }
}

/// Makes the process's temporary home this process's `ORCA_HOME`, so child
/// processes land in the same directory rather than creating their own. A
/// home named while the temporary one was made stays.
#[cfg(any(test, feature = "test-utils"))]
fn adopt_process_temp_home() -> PathBuf {
    static ADOPTING: std::sync::Mutex<()> = std::sync::Mutex::new(());

    let home = process_temp_home();
    let _adopting = ADOPTING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if home_from_environment().is_none() {
        // edition 2024: set_var is unsafe. Only reached while `ORCA_HOME`
        // names no home, and always with the same value.
        unsafe {
            std::env::set_var(ORCA_HOME_ENV, home);
        }
    }
    home.to_path_buf()
}

/// The temporary home every test build in this process falls back to. It is
/// created on first use, inside `<temp dir>/orca-th`, and this process
/// never removes it: a detached child may still be writing to it when this one
/// exits. Instead, the first use in each process removes some of the homes
/// there, and in the legacy group, that were last changed more than a day ago
/// (see `prune_stale_test_homes`). This function does not touch the
/// environment.
#[cfg(any(test, feature = "test-utils"))]
#[doc(hidden)]
pub fn process_temp_home() -> &'static std::path::Path {
    use std::sync::OnceLock;

    static HOME: OnceLock<tempfile::TempDir> = OnceLock::new();
    HOME.get_or_init(|| {
        let mut builder = tempfile::Builder::new();
        builder.prefix(TEST_HOME_PREFIX);
        let group = std::env::temp_dir().join(TEST_HOME_GROUP);
        std::fs::create_dir_all(&group)
            .and_then(|()| builder.tempdir_in(&group))
            .inspect(|_| {
                prune_stale_test_homes(&group, TEST_HOME_PREFIX);
                // No process makes homes in the legacy group any more: once
                // its last one is pruned, it goes too.
                let legacy = std::env::temp_dir().join(LEGACY_TEST_HOME_GROUP);
                prune_stale_test_homes(&legacy, LEGACY_TEST_HOME_PREFIX);
                let _ = std::fs::remove_dir(legacy);
            })
            // Grouping is a convenience: on a temp dir shared between users
            // the group may belong to someone else, and the home must still
            // be created.
            .or_else(|_| builder.tempdir())
            .expect("create the process-wide test Orca home")
    })
    .path()
}

/// The directory, inside the temp dir, that holds every temporary home.
///
/// It and [`TEST_HOME_PREFIX`] are short on purpose. A session's image asset
/// sits about 190 characters below the home it is written in, and on Windows
/// tempfile publishes a file with `MoveFileExW`, which takes no
/// extended-length path and fails past `MAX_PATH` (260): with the GitHub
/// runner's 36-character temp dir, a longer group and prefix pushed the asset
/// tests' paths over it.
#[cfg(any(test, feature = "test-utils"))]
const TEST_HOME_GROUP: &str = "orca-th";

/// What each temporary home's name starts with.
#[cfg(any(test, feature = "test-utils"))]
const TEST_HOME_PREFIX: &str = "h-";

/// The group, and the name prefix, the temporary homes had before e51e7a52.
#[cfg(any(test, feature = "test-utils"))]
const LEGACY_TEST_HOME_GROUP: &str = "orca-test-homes";
#[cfg(any(test, feature = "test-utils"))]
const LEGACY_TEST_HOME_PREFIX: &str = "orca-test-home-";

/// How many stale homes one process removes from a group at most. After a
/// day without tests a group can hold thousands, and removing them all held
/// up the process's first test for seconds; the processes after it take the
/// rest.
#[cfg(any(test, feature = "test-utils"))]
const MAX_PRUNED_TEST_HOMES: usize = 32;

/// How long ago a temporary home must have last changed for another process
/// to remove it: far longer than any test run, and than any child it leaves
/// behind still writing there.
#[cfg(any(test, feature = "test-utils"))]
const STALE_TEST_HOME_AGE: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// Removes from `group` the temporary homes that earlier test processes left
/// there, [`MAX_PRUNED_TEST_HOMES`] at most: each real directory whose name
/// starts with `prefix`, last changed more than [`STALE_TEST_HOME_AGE`] ago.
/// Nothing else in `group` is touched, a link or a file of that name
/// included, and no link is ever followed. Every error is ignored: what
/// cannot be read or removed stays, and the tests go on.
#[cfg(any(test, feature = "test-utils"))]
fn prune_stale_test_homes(group: &std::path::Path, prefix: &str) {
    let Ok(entries) = std::fs::read_dir(group) else {
        return;
    };
    let now = std::time::SystemTime::now();
    let mut pruned = 0;
    for entry in entries.flatten() {
        if pruned == MAX_PRUNED_TEST_HOMES {
            break;
        }
        if !entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(prefix))
        {
            continue;
        }
        // The entry's own metadata, as `symlink_metadata` gives it: a link is
        // never followed, so it is never a directory here. Read from the
        // directory listing, it costs no system call on Windows, where every
        // test process lists the whole group.
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let stale = metadata.is_dir()
            && metadata
                .modified()
                .ok()
                .and_then(|modified| now.duration_since(modified).ok())
                .is_some_and(|age| age > STALE_TEST_HOME_AGE);
        if stale {
            // Removes a link inside the home, never what it names.
            let _ = std::fs::remove_dir_all(entry.path());
            pruned += 1;
        }
    }
}

/// Serializes the orca-core tests that change the process-wide `ORCA_HOME`.
/// The tests below and the config tests share it: with two locks they would
/// overwrite each other's value under a threaded `cargo test`.
#[cfg(test)]
pub(crate) static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::sync::MutexGuard;

    /// Holds the environment lock and puts `RISSO_HOME`, `ORCA_HOME`, `CARGO_MANIFEST_DIR`
    /// and this thread's overrides back the way they were, even when the test
    /// panics.
    struct HomeScope {
        _lock: MutexGuard<'static, ()>,
        original_home: Option<OsString>,
        original_risso_home: Option<OsString>,
        original_manifest_dir: Option<OsString>,
    }

    impl HomeScope {
        fn new() -> Self {
            let lock = ENV_LOCK
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let scope = Self {
                _lock: lock,
                original_home: std::env::var_os(ORCA_HOME_ENV),
                original_risso_home: std::env::var_os(RISSO_HOME_ENV),
                original_manifest_dir: std::env::var_os(CARGO_MANIFEST_DIR_ENV),
            };
            scope.set_risso_env(None);
            scope
        }

        fn set_env(&self, value: &str) {
            unsafe { std::env::set_var(ORCA_HOME_ENV, value) };
        }

        fn remove_env(&self) {
            unsafe { std::env::remove_var(ORCA_HOME_ENV) };
        }

        fn set_risso_env(&self, value: Option<&str>) {
            restore(RISSO_HOME_ENV, value.map(OsString::from));
        }

        fn set_manifest_dir(&self, value: &str) {
            unsafe { std::env::set_var(CARGO_MANIFEST_DIR_ENV, value) };
        }

        fn remove_manifest_dir(&self) {
            unsafe { std::env::remove_var(CARGO_MANIFEST_DIR_ENV) };
        }
    }

    impl Drop for HomeScope {
        fn drop(&mut self) {
            install_test_orca_home(None);
            install_host_orca_home(None);
            restore(ORCA_HOME_ENV, self.original_home.take());
            restore(RISSO_HOME_ENV, self.original_risso_home.take());
            restore(CARGO_MANIFEST_DIR_ENV, self.original_manifest_dir.take());
        }
    }

    fn restore(key: &str, original: Option<OsString>) {
        unsafe {
            match original {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
    }

    #[test]
    fn orca_home_falls_back_to_a_process_temp_dir_in_tests() {
        let scope = HomeScope::new();
        scope.remove_env();

        let first = orca_home().expect("a test build always resolves a home");
        let second = orca_home().expect("a test build always resolves a home");

        assert_eq!(first, second, "the fallback is one directory per process");
        assert!(
            first.starts_with(std::env::temp_dir()),
            "{} is not under the temp dir",
            first.display()
        );
        assert_ne!(
            Some(first.clone()),
            dirs::home_dir().map(|home| home.join(".orca")),
            "a test build must never fall back to the real Orca home"
        );
        assert!(first.is_dir(), "{} was not created", first.display());
        assert_eq!(
            std::env::var_os(ORCA_HOME_ENV),
            Some(first.into_os_string()),
            "child processes inherit the same home"
        );
    }

    #[test]
    fn default_home_resolver_matrix() {
        let risso_shapes = [
            "absent",
            "empty",
            "stray",
            MARKER_FILE,
            HOME_MARKER_FILE,
            "file",
        ];
        #[cfg(not(unix))]
        let legacy_shapes = ["absent", "directory"];
        #[cfg(unix)]
        let legacy_shapes = ["absent", "directory", "link", "broken"];
        #[cfg(unix)]
        let risso_shapes = risso_shapes.into_iter().chain(["link"]);
        for current in risso_shapes {
            for &old in &legacy_shapes {
                let account = tempfile::tempdir().unwrap();
                #[cfg(unix)]
                let external = tempfile::tempdir().unwrap();
                let risso = account.path().join(".risso");
                let orca = account.path().join(".orca");
                match current {
                    "absent" => {}
                    "file" => std::fs::write(&risso, b"file").unwrap(),
                    #[cfg(unix)]
                    "link" => {
                        let target = account.path().join("marked");
                        std::fs::create_dir(&target).unwrap();
                        std::fs::write(target.join(HOME_MARKER_FILE), b"").unwrap();
                        fixture_link(&target, &risso);
                    }
                    _ => {
                        std::fs::create_dir(&risso).unwrap();
                        if current != "empty" {
                            std::fs::write(risso.join(current), b"").unwrap();
                        }
                    }
                }
                match old {
                    "directory" => std::fs::create_dir(&orca).unwrap(),
                    #[cfg(unix)]
                    "link" => fixture_link(external.path(), &orca),
                    #[cfg(unix)]
                    "broken" => fixture_link(Path::new("missing-legacy-target"), &orca),
                    _ => {}
                }
                let expected = if ["directory", "link"].contains(&old)
                    && ![MARKER_FILE, HOME_MARKER_FILE, "link"].contains(&current)
                {
                    orca
                } else {
                    risso
                };
                assert_eq!(default_home_in(account.path()), expected, "{current}/{old}");
            }
        }
    }

    #[cfg(unix)]
    fn fixture_link(target: &Path, path: &Path) {
        std::os::unix::fs::symlink(target, path).unwrap();
    }

    #[test]
    fn claim_is_private_idempotent_and_skips_explicit_or_legacy_homes() {
        let account = tempfile::tempdir().unwrap();
        let risso = account.path().join(".risso");
        for variable in [RISSO_HOME_ENV, ORCA_HOME_ENV] {
            assert!(
                !claim_default_home_in(account.path(), |name| (name == variable)
                    .then(|| "separate".into()))
                .unwrap()
            );
            assert!(!risso.exists());
        }
        assert!(claim_default_home_in(account.path(), |_| None).unwrap());
        assert!(risso.join(HOME_MARKER_FILE).is_file());
        assert!(!claim_default_home_in(account.path(), |_| None).unwrap());

        let account = tempfile::tempdir().unwrap();
        let risso = account.path().join(".risso");
        let orca = account.path().join(".orca");
        std::fs::create_dir(&orca).unwrap();
        assert!(!claim_default_home_in(account.path(), |_| None).unwrap());
        assert!(!risso.exists());
        std::fs::create_dir(&risso).unwrap();
        std::fs::write(risso.join("config.toml"), b"# stray").unwrap();
        assert!(!claim_default_home_in(account.path(), |_| None).unwrap());
        assert!(!risso.join(HOME_MARKER_FILE).exists());
        assert_eq!(default_home_in(account.path()), orca);
    }

    #[cfg(unix)]
    #[test]
    fn external_legacy_links_are_homes_but_compatibility_links_are_not() {
        let account = tempfile::tempdir().unwrap();
        let current = account.path().join(".risso");
        let legacy = account.path().join(".orca");
        let external = tempfile::tempdir().unwrap();
        std::fs::create_dir(&current).unwrap();
        std::os::unix::fs::symlink(external.path(), &legacy).unwrap();
        assert_eq!(default_home_in(account.path()), legacy);
        assert!(!claim_default_home_in(account.path(), |_| None).unwrap());
        assert!(!current.join(HOME_MARKER_FILE).exists());

        std::fs::write(current.join(HOME_MARKER_FILE), b"").unwrap();
        std::fs::remove_file(&legacy).unwrap();
        std::os::unix::fs::symlink(".risso", &legacy).unwrap();
        assert_eq!(default_home_in(account.path()), current);

        std::fs::remove_file(&legacy).unwrap();
        std::os::unix::fs::symlink("missing", &legacy).unwrap();
        assert_eq!(default_home_in(account.path()), current);
    }

    #[cfg(unix)]
    #[test]
    fn claimed_marker_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;

        let account = tempfile::tempdir().unwrap();
        assert!(claim_default_home_in(account.path(), |_| None).unwrap());
        let mode = std::fs::metadata(account.path().join(".risso/.risso-home"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn risso_home_wins_over_orca_home() {
        let scope = HomeScope::new();
        scope.set_env("/b");
        scope.set_risso_env(Some("/a"));
        assert_eq!(home_from_environment(), Some(PathBuf::from("/a")));
        install_test_orca_home(Some(PathBuf::from("/override")));
        assert_eq!(orca_home(), Some(PathBuf::from("/override")));
        scope.set_risso_env(None);
        assert_eq!(home_from_environment(), Some(PathBuf::from("/b")));
        install_test_orca_home(None);
        scope.set_env("/x");
        for blank in ["", "  "] {
            scope.set_risso_env(Some(blank));
            assert_eq!(home_from_environment(), None);
            assert_eq!(orca_home(), default_orca_home());
        }
    }

    #[test]
    fn orca_home_prefers_the_override_then_the_environment() {
        let scope = HomeScope::new();
        scope.set_env("/a");
        assert_eq!(orca_home(), Some(PathBuf::from("/a")));
        assert_eq!(current_orca_home_override(), None);

        install_test_orca_home(Some(PathBuf::from("/b")));
        assert_eq!(orca_home(), Some(PathBuf::from("/b")));
        assert_eq!(current_orca_home_override(), Some(PathBuf::from("/b")));

        install_test_orca_home(None);
        assert_eq!(
            orca_home(),
            Some(PathBuf::from("/a")),
            "clearing the override puts the environment's home back"
        );
        assert_eq!(current_orca_home_override(), None);
    }

    #[test]
    fn orca_home_treats_a_blank_environment_value_as_unset() {
        let scope = HomeScope::new();
        scope.remove_env();
        let fallback = orca_home().expect("a test build always resolves a home");

        for blank in ["", "  "] {
            scope.set_env(blank);
            assert_eq!(
                orca_home(),
                Some(fallback.clone()),
                "ORCA_HOME={blank:?} names no home"
            );
        }
    }

    #[test]
    fn orca_home_in_a_test_utils_build_keeps_the_user_default_outside_cargo() {
        let scope = HomeScope::new();
        scope.remove_env();
        scope.remove_manifest_dir();

        let account = tempfile::tempdir().unwrap();
        assert_eq!(
            test_utils_default_home(Some(account.path())),
            Some(account.path().join(".risso"))
        );
        std::fs::create_dir(account.path().join(".orca")).unwrap();
        assert_eq!(
            test_utils_default_home(Some(account.path())),
            Some(account.path().join(".orca"))
        );
        std::fs::create_dir(account.path().join(".risso")).unwrap();
        assert_eq!(
            test_utils_default_home(Some(account.path())),
            Some(account.path().join(".orca"))
        );
        std::fs::write(account.path().join(".risso").join(HOME_MARKER_FILE), b"").unwrap();
        assert_eq!(
            test_utils_default_home(Some(account.path())),
            Some(account.path().join(".risso"))
        );
        assert_eq!(std::env::var_os(ORCA_HOME_ENV), None);
    }

    #[test]
    fn orca_home_in_a_test_utils_build_uses_the_temp_home_under_cargo() {
        let scope = HomeScope::new();
        scope.remove_env();
        scope.set_manifest_dir("/somewhere/crates/orca-core");

        let home = test_utils_default_home(None).expect("a test run always has a home");

        assert_eq!(home, process_temp_home());
        assert_eq!(std::env::var_os(ORCA_HOME_ENV), Some(home.into_os_string()));
    }

    /// Creating the temporary home takes a while the first time. A test that
    /// holds its environment lock may name a home of its own meanwhile.
    #[test]
    fn adopting_the_temp_home_leaves_a_home_named_meanwhile() {
        let scope = HomeScope::new();
        scope.set_env("/a-home-another-test-named");

        assert_eq!(adopt_process_temp_home(), process_temp_home());

        assert_eq!(
            std::env::var_os(ORCA_HOME_ENV),
            Some("/a-home-another-test-named".into())
        );
    }

    #[test]
    fn orca_home_groups_the_process_temp_homes_in_one_directory() {
        let group = std::env::temp_dir().join(TEST_HOME_GROUP);

        assert_eq!(
            process_temp_home().parent(),
            Some(group.as_path()),
            "{} is not inside {}",
            process_temp_home().display(),
            group.display()
        );
    }

    /// The temporary home adds at most 17 characters to the temp dir's path:
    /// `orca-th`, a separator, `h-` and tempfile's six random characters, and
    /// a separator the temp dir may lack. On the GitHub Windows runner that
    /// keeps the asset tests' longest path near 245 characters, under
    /// `MAX_PATH` (see [`TEST_HOME_GROUP`]); a longer group or prefix broke
    /// them.
    #[test]
    fn the_process_temp_home_keeps_its_path_short() {
        let temp_dir = std::env::temp_dir();
        let added = process_temp_home()
            .as_os_str()
            .len()
            .saturating_sub(temp_dir.as_os_str().len());
        let budget = 17;
        assert!(
            added <= budget,
            "{} adds {added} characters to {}, more than {budget}",
            process_temp_home().display(),
            temp_dir.display()
        );
    }

    #[test]
    fn orca_home_prefers_the_host_override_over_the_test_override() {
        let _scope = HomeScope::new();
        install_test_orca_home(Some(PathBuf::from("/test")));
        install_host_orca_home(Some(PathBuf::from("/host")));
        assert_eq!(orca_home(), Some(PathBuf::from("/host")));
        assert_eq!(current_orca_home_override(), Some(PathBuf::from("/host")));
        assert_eq!(current_test_orca_home(), Some(PathBuf::from("/test")));

        install_host_orca_home(None);
        assert_eq!(orca_home(), Some(PathBuf::from("/test")));
        assert_eq!(current_orca_home_override(), Some(PathBuf::from("/test")));
    }

    /// Sets when `directory` was last changed to `age` ago.
    #[cfg(unix)]
    fn last_changed(directory: &std::path::Path, age: std::time::Duration) {
        std::fs::File::open(directory)
            .and_then(|opened| opened.set_modified(std::time::SystemTime::now() - age))
            .expect("set when the directory was last changed");
    }

    #[cfg(unix)]
    const HOURS: std::time::Duration = std::time::Duration::from_secs(60 * 60);

    /// Only the test homes left more than a day ago go: a younger one stays,
    /// and so does everything else, an old entry included, and whatever a
    /// link names. A link is never followed, and never taken for a home,
    /// however old it, or what it names, is.
    #[cfg(unix)]
    #[test]
    fn pruning_removes_only_the_test_homes_left_more_than_a_day_ago() {
        let group = tempfile::tempdir().expect("a scratch group");
        let entry = |name: &str| group.path().join(name);
        let stale = entry(&format!("{TEST_HOME_PREFIX}stale"));
        let recent = entry(&format!("{TEST_HOME_PREFIX}recent"));
        let fresh = entry(&format!("{TEST_HOME_PREFIX}fresh"));
        let unrelated = entry("unrelated-stale");
        let file = entry(&format!("{TEST_HOME_PREFIX}file"));
        let target = entry("linked-stale");
        let link = entry(&format!("{TEST_HOME_PREFIX}link"));
        for directory in [&stale, &recent, &fresh, &unrelated, &target] {
            std::fs::create_dir(directory).expect("a directory");
            std::fs::write(directory.join("content"), b"").expect("its content");
        }
        std::fs::write(&file, b"").expect("a file");
        fixture_link(&target, &link);
        for directory in [&stale, &unrelated, &target] {
            last_changed(directory, 25 * HOURS);
        }
        last_changed(&recent, 23 * HOURS);
        // The link's own time, not its target's: `touch -h` is the portable
        // way to set it.
        let touched = std::process::Command::new("touch")
            .args(["-h", "-t", "200001010000"])
            .arg(&link)
            .status()
            .expect("run touch");
        assert!(touched.success(), "touch -h failed: {touched}");

        prune_stale_test_homes(group.path(), TEST_HOME_PREFIX);

        assert!(!stale.exists(), "the stale test home is still there");
        for kept in [&recent, &fresh, &unrelated, &target] {
            assert!(
                kept.join("content").exists(),
                "{} lost its content",
                kept.display()
            );
        }
        assert!(file.exists(), "the file went");
        assert!(
            std::fs::symlink_metadata(&link).is_ok_and(|meta| meta.file_type().is_symlink()),
            "the link went"
        );
    }

    /// After a day without tests the group can hold thousands of stale
    /// homes. One process removes a bounded number of them, so its first
    /// test is not held up for seconds; the processes after it take the rest.
    #[cfg(unix)]
    #[test]
    fn pruning_removes_a_bounded_number_of_homes_at_a_time() {
        let group = tempfile::tempdir().expect("a scratch group");
        let count = MAX_PRUNED_TEST_HOMES + 8;
        for index in 0..count {
            let home = group.path().join(format!("{TEST_HOME_PREFIX}{index}"));
            std::fs::create_dir(&home).expect("a stale test home");
            last_changed(&home, 25 * HOURS);
        }
        let left = || std::fs::read_dir(group.path()).expect("the group").count();

        prune_stale_test_homes(group.path(), TEST_HOME_PREFIX);
        assert_eq!(left(), count - MAX_PRUNED_TEST_HOMES);
        prune_stale_test_homes(group.path(), TEST_HOME_PREFIX);
        assert_eq!(left(), 0);
    }

    /// The group the temporary homes went to before e51e7a52 is pruned too,
    /// and goes once it is empty: no process makes homes there any more.
    #[cfg(unix)]
    #[test]
    fn the_first_home_of_a_process_prunes_the_legacy_group() {
        const CHILD_ENV: &str = "ORCA_TEST_HOME_PRUNING_CHILD";
        if std::env::var_os(CHILD_ENV).is_some() {
            let _ = process_temp_home();
            return;
        }
        let temp = tempfile::tempdir().expect("a scratch temp dir");
        let legacy = temp.path().join(LEGACY_TEST_HOME_GROUP);
        let stale = legacy.join(format!("{LEGACY_TEST_HOME_PREFIX}stale"));
        std::fs::create_dir_all(&stale).expect("a stale legacy test home");
        std::fs::write(stale.join("content"), b"").expect("its content");
        last_changed(&stale, 25 * HOURS);

        let child = std::process::Command::new(std::env::current_exe().expect("test executable"))
            .args([
                "--exact",
                "home::tests::the_first_home_of_a_process_prunes_the_legacy_group",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD_ENV, "1")
            .env("TMPDIR", temp.path())
            .output()
            .expect("run the test in a process of its own");

        assert!(
            child.status.success() && String::from_utf8_lossy(&child.stdout).contains("1 passed"),
            "the child failed ({}): {}{}",
            child.status,
            String::from_utf8_lossy(&child.stdout),
            String::from_utf8_lossy(&child.stderr)
        );
        assert!(!legacy.exists(), "the legacy group is still there");
    }

    /// The first home of a process prunes the group it is created in. The
    /// test runs in a process of its own whose temp dir is a scratch one, so
    /// that it never touches the real group.
    #[cfg(unix)]
    #[test]
    fn the_first_home_of_a_process_prunes_the_stale_homes_beside_it() {
        const CHILD_ENV: &str = "ORCA_TEST_HOME_PRUNING_CHILD";
        if std::env::var_os(CHILD_ENV).is_some() {
            let _ = process_temp_home();
            return;
        }
        let temp = tempfile::tempdir().expect("a scratch temp dir");
        let group = temp.path().join(TEST_HOME_GROUP);
        let stale = group.join(format!("{TEST_HOME_PREFIX}stale"));
        std::fs::create_dir_all(&stale).expect("a stale test home");
        last_changed(&stale, 25 * HOURS);

        let child = std::process::Command::new(std::env::current_exe().expect("test executable"))
            .args([
                "--exact",
                "home::tests::the_first_home_of_a_process_prunes_the_stale_homes_beside_it",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD_ENV, "1")
            .env("TMPDIR", temp.path())
            .output()
            .expect("run the test in a process of its own");

        assert!(
            child.status.success() && String::from_utf8_lossy(&child.stdout).contains("1 passed"),
            "the child failed ({}): {}{}",
            child.status,
            String::from_utf8_lossy(&child.stdout),
            String::from_utf8_lossy(&child.stderr)
        );
        assert!(!stale.exists(), "the stale test home is still there");
        let homes = std::fs::read_dir(&group)
            .expect("the group")
            .map(|entry| entry.expect("an entry").file_name())
            .collect::<Vec<_>>();
        assert!(
            homes.len() == 1
                && homes[0]
                    .to_str()
                    .is_some_and(|name| name.starts_with(TEST_HOME_PREFIX)),
            "the group holds {homes:?}, not just the child's own home"
        );
    }
}
