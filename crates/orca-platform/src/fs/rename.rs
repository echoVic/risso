//! Rename without replacing a destination.

use std::io;
use std::path::Path;

/// Rename `source` to `destination` while preserving an entry that appeared
/// after the caller inspected the destination. Platforms with a native
/// no-replace primitive use it. Older filesystems fall back to a check and a
/// normal rename, which keeps the behavior available where the primitive is
/// unavailable but cannot close the final race.
pub fn rename_noreplace(source: &Path, destination: &Path) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        linux::rename_noreplace(source, destination)
    }
    #[cfg(target_os = "macos")]
    {
        macos::rename_noreplace(source, destination)
    }
    #[cfg(windows)]
    {
        windows::rename_noreplace(source, destination)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        if destination.symlink_metadata().is_ok() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "destination exists",
            ));
        }
        // This fallback is necessarily racy on unsupported platforms.
        std::fs::rename(source, destination)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_destination_is_reported_as_a_clash() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source");
        let destination = directory.path().join("destination");
        std::fs::write(&source, b"source").unwrap();
        std::fs::write(&destination, b"destination").unwrap();
        let error = rename_noreplace(&source, &destination).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&source).unwrap(), b"source");
        assert_eq!(std::fs::read(&destination).unwrap(), b"destination");
    }

    #[cfg(windows)]
    #[test]
    fn rename_noreplace_works_past_max_path() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("a".repeat(128)).join("b".repeat(128));
        std::fs::create_dir_all(&directory).unwrap();
        let source = directory.join("source");
        let destination = directory.join("destination");
        assert!(source.as_os_str().len() > 260);
        std::fs::write(&source, b"source").unwrap();
        rename_noreplace(&source, &destination).unwrap();
        assert!(!source.exists());
        assert_eq!(std::fs::read(&destination).unwrap(), b"source");
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    const RENAME_NOREPLACE: libc::c_uint = 1;

    pub(super) fn rename_noreplace(source: &Path, destination: &Path) -> io::Result<()> {
        let source_path = source;
        let destination_path = destination;
        let source = CString::new(source.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "source contains NUL"))?;
        let destination = CString::new(destination.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "destination contains NUL"))?;
        // SAFETY: Both C strings are NUL-terminated and live through the
        // syscall. The directory descriptors and the no-replace flag are
        // valid constants from libc.
        let result = unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                libc::AT_FDCWD,
                source.as_ptr(),
                libc::AT_FDCWD,
                destination.as_ptr(),
                RENAME_NOREPLACE,
            )
        };
        if result == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if matches!(
            error.raw_os_error(),
            Some(libc::ENOSYS | libc::EINVAL | libc::EOPNOTSUPP)
        ) {
            if destination_path.symlink_metadata().is_ok() {
                return Err(io::Error::new(io::ErrorKind::AlreadyExists, error));
            }
            // Older kernels and filesystems do not expose renameat2.
            return std::fs::rename(source_path, destination_path);
        }
        Err(error)
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use std::ffi::{CString, c_char, c_int};
    use std::os::unix::ffi::OsStrExt;

    const RENAME_EXCL: c_int = 0x0000_0004;

    unsafe extern "C" {
        fn renamex_np(from: *const c_char, to: *const c_char, flags: c_int) -> c_int;
    }

    pub(super) fn rename_noreplace(source: &Path, destination: &Path) -> io::Result<()> {
        let source_path = source;
        let destination_path = destination;
        let source = CString::new(source.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "source contains NUL"))?;
        let destination = CString::new(destination.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "destination contains NUL"))?;
        // SAFETY: Both C strings are NUL-terminated and live through the call,
        // and RENAME_EXCL is the supported no-replace flag for renamex_np.
        let result = unsafe { renamex_np(source.as_ptr(), destination.as_ptr(), RENAME_EXCL) };
        if result == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if matches!(error.raw_os_error(), Some(libc::ENOTSUP | libc::EINVAL)) {
            if destination_path.symlink_metadata().is_ok() {
                return Err(io::Error::new(io::ErrorKind::AlreadyExists, error));
            }
            // Older macOS filesystems do not expose renamex_np exclusion.
            return std::fs::rename(source_path, destination_path);
        }
        Err(error)
    }
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};

    pub(super) fn rename_noreplace(source: &Path, destination: &Path) -> io::Result<()> {
        let source = wide(source);
        let destination = wide(destination);
        // SAFETY: `wide` returns NUL-terminated paths that live through the
        // call, and MOVEFILE_WRITE_THROUGH is a valid MoveFileExW flag.
        let result = unsafe {
            MoveFileExW(
                source.as_ptr(),
                destination.as_ptr(),
                MOVEFILE_WRITE_THROUGH,
            )
        };
        if result != 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    fn wide(path: &Path) -> Vec<u16> {
        crate::fs::extended_length_path(path)
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect()
    }
}
