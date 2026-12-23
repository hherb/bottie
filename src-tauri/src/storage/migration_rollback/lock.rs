//! Lets one process at a time prepare the store, so a second Bottie cannot roll back or repeat a
//! promotion that the first one has under way (#319).

use std::{
    fs::{File, OpenOptions, TryLockError},
    io::ErrorKind,
    path::Path,
};

use crate::storage::error::log_step;

/// Kept beside the store for good: deleting it would let two processes lock two different files.
const LOCK_FILE: &str = ".bottie-migration.lock";
const STEP: &str = "migration lock";

/// Waits for any other process that is preparing this store. The lock ends when the returned file
/// is dropped or its process dies, so a crash never leaves it behind.
///
/// `None` means the lock could not be taken, as on a file system without locks. The start then
/// goes on unprotected, as every start did before #319: refusing would lock the user out.
///
/// It is not reentrant: taking it twice in one process waits forever.
pub(super) fn lock_store(live: &Path) -> Option<File> {
    // shortcut: this does not stop an older Bottie that already has the store open from writing
    // to it during an update; that needs a lock held for as long as the app runs.
    // Not append-only: Windows cannot lock a file opened that way.
    let locked = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(live.with_file_name(LOCK_FILE))
        .and_then(|file| match file.try_lock() {
            Ok(()) => Ok(file),
            Err(TryLockError::WouldBlock) => {
                log_step(STEP, "waiting for another Bottie to finish with the store");
                // A signal must not end the wait: this start would go on beside the other one.
                loop {
                    match file.lock() {
                        Err(error) if error.kind() == ErrorKind::Interrupted => {}
                        locked => break locked.map(|()| file),
                    }
                }
            }
            Err(TryLockError::Error(error)) => Err(error),
        });
    locked
        .inspect_err(|error| log_step(STEP, format!("{}; going on without it", error.kind())))
        .ok()
}
