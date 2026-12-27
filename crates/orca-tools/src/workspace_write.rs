//! The file a `write_file` or `edit` call writes, opened through handles
//! taken from the workspace root, as `apply_patch` writes: a link or junction
//! put in place of the file, or of a folder above it, after the path was
//! checked makes the write fail instead of being followed.

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use orca_platform::fs::{FileAccess, VerifiedDirectory};

use crate::workspace_read::{open_root_for_write, open_workspace_file};

/// A file a write may land on: `path` is inside `root`, the resolved
/// workspace, and no part of it below `root` was a link when it was checked.
#[derive(Debug)]
pub(crate) struct WriteTarget {
    pub(crate) root: PathBuf,
    pub(crate) path: PathBuf,
}

/// Why [`WriteTarget::open`] gave no file.
#[derive(Debug)]
pub(crate) enum OpenFailure {
    /// The file, or a folder above it, is now a link or junction, which is
    /// not followed wherever it leads.
    Link,
    /// A missing folder could not be created.
    Folder(io::Error),
    /// The file, or a folder above it, could not be opened, the file could
    /// not be created, or it is not a regular file.
    File(io::Error),
}

impl WriteTarget {
    /// Opens the file to read and write it, one folder at a time from the
    /// root without following a link at any step. With `create`, missing
    /// folders and a missing file are created there; without it, a missing
    /// one is an error.
    pub(crate) fn open(&self, create: bool) -> Result<File, OpenFailure> {
        let (folders, name) = self.parts().map_err(OpenFailure::File)?;
        let mut directory = open_root_for_write(&self.root).map_err(OpenFailure::File)?;
        // Another call can create a missing folder or file at the same time;
        // what it made is then opened like any other, never a link.
        for folder in folders {
            directory = match directory.child(folder) {
                Ok(child) => child,
                Err(error) if create && error.kind() == io::ErrorKind::NotFound => directory
                    .create_directory(folder)
                    .or_else(|error| match error.kind() {
                        io::ErrorKind::AlreadyExists => Ok(()),
                        _ => Err(error),
                    })
                    .and_then(|()| directory.child(folder))
                    .map_err(|error| link_or(&directory, folder, error, OpenFailure::Folder))?,
                Err(error) => return Err(link_or(&directory, folder, error, OpenFailure::File)),
            };
        }
        let open_regular = || match directory.entry_is_regular_file(name) {
            Ok(true) => directory.open_file(name, FileAccess::Update),
            Ok(false) => Err(not_regular()),
            Err(error) => Err(error),
        };
        let file = match open_regular() {
            Err(error) if create && error.kind() == io::ErrorKind::NotFound => directory
                .create_file(name)
                .or_else(|error| match error.kind() {
                    io::ErrorKind::AlreadyExists => open_regular(),
                    _ => Err(error),
                }),
            opened => opened,
        }
        .map_err(|error| link_or(&directory, name, error, OpenFailure::File))?;
        // The entry can change between the check above and the open. A file
        // with more than one hard link is written like any other, unlike
        // `apply_patch`, which refuses it: a cloned repository cannot bring a
        // hard link to a file outside, and package managers such as pnpm
        // link package files into node_modules.
        match file.metadata() {
            Ok(metadata) if metadata.is_file() => Ok(file),
            Ok(_) => Err(OpenFailure::File(not_regular())),
            Err(error) => Err(OpenFailure::File(error)),
        }
    }

    /// Opens the file to read it, one folder at a time from the root without
    /// following a link at any step.
    pub(crate) fn open_to_read(&self) -> io::Result<File> {
        open_workspace_file(&self.root, &self.path)
    }

    /// The folders from the root down to the file, and the file's name.
    fn parts(&self) -> io::Result<(impl Iterator<Item = &OsStr>, &OsStr)> {
        let relative = self
            .path
            .strip_prefix(&self.root)
            .map_err(|_| io::Error::from(io::ErrorKind::PermissionDenied))?;
        let name = relative.file_name().ok_or_else(not_regular)?;
        let folders = relative.parent().map(Path::iter).into_iter().flatten();
        Ok((folders, name))
    }
}

/// Replaces what `file` holds with `contents`.
pub(crate) fn replace_contents(file: &mut File, contents: &[u8]) -> io::Result<()> {
    file.set_len(0)?;
    file.seek(SeekFrom::Start(0))?;
    file.write_all(contents)
}

/// [`OpenFailure::Link`] when `name` in `directory` is a link or junction,
/// else `error` as `failure`.
fn link_or(
    directory: &VerifiedDirectory,
    name: &OsStr,
    error: io::Error,
    failure: fn(io::Error) -> OpenFailure,
) -> OpenFailure {
    if directory.read_link(name).is_ok() {
        OpenFailure::Link
    } else {
        failure(error)
    }
}

fn not_regular() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "not a regular file")
}
