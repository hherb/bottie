//! The files of one SQLite database on disk, the main file and its sidecars: moving and removing them together. Also
//! `remove_dir_checked`, the same checked removal for a folder tree.

use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use super::fault_seam::{Fault, injected, unless_injected};

/// The files SQLite keeps beside a database. It replays a leftover journal or WAL into whatever database is there.
/// The -shm holds no data, so it comes first: `install_backup` moves them aside in this order and stops at the first
/// that will not move, so the journal and the WAL are then still in place.
pub(super) const DATABASE_SIDECAR_SUFFIXES: [&str; 3] = ["-shm", "-journal", "-wal"];

/// Renames each file of a database in `order` and stops at the first failure. A file that is not there is skipped. A
/// test can make the WAL's rename fail by arming `wal_fault`.
pub(super) fn move_database(
    from: &Path,
    to: &Path,
    order: &[&str],
    wal_fault: Fault,
) -> std::io::Result<()> {
    for &suffix in order {
        if suffix == "-wal" && injected(wal_fault) {
            return Err(std::io::Error::other("injected rename failure"));
        }
        match fs::rename(with_suffix(from, suffix), with_suffix(to, suffix)) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

/// The path of one file of the database at `path`; the empty suffix is the main file.
pub(super) fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    name.into()
}

/// Removes the exact temporary database and any SQLite sidecars left by validation.
pub(super) fn remove_database_files(path: &Path) {
    let _ = remove_database_files_checked(path);
}

/// Removes a database and its SQLite sidecars. It tries every file and returns the first failure (#319).
///
/// A file that was already absent counts as removed. Use this where a leftover matters, e.g. a WAL that SQLite
/// would replay into the next database opened at `path` (#279).
pub(super) fn remove_database_files_checked(path: &Path) -> std::io::Result<()> {
    let main_removed = remove_file_checked(path);
    let sidecars_removed = remove_database_sidecars(path);
    main_removed.and(sidecars_removed)
}

/// Removes only the SQLite sidecars of one exact database path. It tries each and returns the first failure.
pub(super) fn remove_database_sidecars(path: &Path) -> std::io::Result<()> {
    let mut all_removed = Ok(());
    for suffix in DATABASE_SIDECAR_SUFFIXES {
        all_removed = all_removed.and(remove_sidecar(path, suffix));
    }
    all_removed
}

/// Removes one SQLite sidecar of the database at `path`; one that was already absent counts as removed.
pub(super) fn remove_sidecar(path: &Path, suffix: &str) -> std::io::Result<()> {
    remove_file_checked(&with_suffix(path, suffix))
}

/// Removes one file; a file that was already absent counts as removed.
fn remove_file_checked(path: &Path) -> std::io::Result<()> {
    let removed = match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    };
    // The removal runs even when a test makes it report a failure.
    unless_injected(Fault::RemoveChecked, || removed)
}

/// Removes a folder tree; a folder that was already absent counts as removed.
pub(super) fn remove_dir_checked(path: &Path) -> std::io::Result<()> {
    let removed = match fs::remove_dir_all(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    };
    // The removal runs even when a test makes it report a failure.
    unless_injected(Fault::RemoveChecked, || removed)
}
