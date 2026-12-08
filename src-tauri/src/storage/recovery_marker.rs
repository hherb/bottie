//! A file that keeps the store paused for recovery across relaunches (#277).
//!
//! The pause itself is an in-memory flag (`ConversationStore::require_recovery`). Startup only detects SQLite
//! corruption, so without this file a relaunch would open a half-restored store that reads as healthy, or start an
//! empty one when a failed recovery left nothing at the live path. The file is empty: only its presence matters.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

/// Kept beside the live database, like the attachment and generated-asset folders.
const RECOVERY_MARKER_FILE: &str = ".bottie-recovery-required";

/// The marker's path for the database at `live`.
fn recovery_marker_path(live: &Path) -> PathBuf {
    live.parent()
        .unwrap_or_else(|| Path::new("."))
        .join(RECOVERY_MARKER_FILE)
}

/// Writes the marker and flushes it to disk, so a crash right after still leaves the store paused.
pub(super) fn write_recovery_marker(live: &Path) -> io::Result<()> {
    fs::File::create(recovery_marker_path(live))?.sync_all()
}

/// Removes the marker after a successful recovery; a marker that is already gone counts as removed.
pub(super) fn remove_recovery_marker(live: &Path) -> io::Result<()> {
    match fs::remove_file(recovery_marker_path(live)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// Whether the marker exists, i.e. the next launch will start in recovery.
pub(super) fn recovery_marker_exists(live: &Path) -> bool {
    recovery_marker_path(live).exists()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_marker_is_written_found_and_removed_beside_the_database() {
        let live = super::super::tests::test_database_path();

        assert!(!recovery_marker_exists(&live));
        write_recovery_marker(&live).expect("marker should be written");
        assert!(recovery_marker_exists(&live));
        remove_recovery_marker(&live).expect("marker should be removed");
        assert!(!recovery_marker_exists(&live));
        remove_recovery_marker(&live).expect("a missing marker counts as removed");
    }
}
