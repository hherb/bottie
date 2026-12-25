//! Replacing an earlier manual backup: where its `-wal`, `-shm` and `-journal` files wait while the new backup takes
//! its place.

use std::{fs, path::Path};

use super::StorageError;
use super::backup::backup_directory;
use super::database_files::{
    DATABASE_SIDECAR_SUFFIXES, move_database, remove_database_sidecars, remove_sidecar,
};
use super::error::log_failed;
use super::fault_seam::Fault;

/// Names an earlier backup's `-wal`, `-shm` and `-journal` files while a new backup takes its place
/// (`install_backup`). No sweep matches it.
const EARLIER_BACKUP_PREFIX: &str = ".bottie-earlier-backup";

/// Renames a finished backup into place, over any earlier backup there.
///
/// SQLite would replay a WAL or journal left from the earlier file into the new backup, so one that stays fails the
/// backup (#323). They can also hold commits that are nowhere else in the earlier backup, so they are only moved aside
/// until the new backup is in place, and go back if it cannot take that place (#327).
pub(super) fn install_backup(staging: &Path, destination: &Path) -> Result<(), StorageError> {
    // Not a staging name: the sweep must never delete a file that could not be put back.
    let aside = backup_directory(destination).join(format!(
        "{EARLIER_BACKUP_PREFIX}-{}.sqlite3",
        uuid::Uuid::new_v4()
    ));
    let installed = move_database(
        destination,
        &aside,
        &DATABASE_SIDECAR_SUFFIXES,
        Fault::MoveAside,
    )
    .map_err(|error| {
        format!(
            "moving an earlier -wal, -shm or -journal file away: {}",
            error.kind()
        )
    })
    .and_then(|()| fs::rename(staging, destination).map_err(|error| error.kind().to_string()));
    if let Err(failure) = installed {
        // The -shm is deleted, not put back: SQLite rebuilds it, so it must not keep the others from going back.
        let put_back = move_database(&aside, destination, &["-journal", "-wal"], Fault::PutBack);
        log_failed(
            "backup",
            "remove an earlier -shm file",
            remove_sidecar(&aside, "-shm"),
        );
        return Err(StorageError::backup_because(match put_back {
            Ok(()) => failure,
            Err(error) => format!(
                "{failure}; the earlier backup's -wal or -journal file could not be put back ({}) and is kept beside \
                 it as a {EARLIER_BACKUP_PREFIX} file",
                error.kind()
            ),
        }));
    }
    // The new backup is complete, and nothing reads these files under their new names.
    log_failed(
        "backup",
        "remove an earlier -wal, -shm or -journal file",
        remove_database_sidecars(&aside),
    );
    Ok(())
}
