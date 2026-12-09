//! A file that keeps the store paused for recovery across relaunches (#277).
//!
//! The pause itself is an in-memory flag (`ConversationStore::require_recovery`). Startup only detects SQLite
//! corruption, so without this file a relaunch would open a half-restored store that reads as healthy, or start an
//! empty one when a failed recovery left nothing at the live path. Its presence is what pauses the store. A restore
//! also writes its pre-restore safety copy's file name into it, so recovery can offer that copy (#283).

use std::{
    fs, io,
    io::Write,
    path::{Path, PathBuf},
};

use super::{
    backup::{safety_copy_timestamp_ms, validate_restore_source},
    fault_seam::{Fault, injected},
};

/// Kept beside the live database, like the attachment and generated-asset folders.
const RECOVERY_MARKER_FILE: &str = ".bottie-recovery-required";

/// The marker's path for the database at `live`.
fn recovery_marker_path(live: &Path) -> PathBuf {
    live.parent()
        .unwrap_or_else(|| Path::new("."))
        .join(RECOVERY_MARKER_FILE)
}

/// Writes the marker through a synced temporary file and a rename, then flushes, on Unix, its folder entry, so a
/// crash at any point leaves either the old marker or the whole new one. Windows offers no folder flush through `std`.
///
/// With `safety_copy`, the marker names that file (it must sit beside the database). Without it, an existing marker
/// is kept as it is, so pausing a store mid-restore never forgets the copy recovery should offer.
pub(super) fn write_recovery_marker(live: &Path, safety_copy: Option<&Path>) -> io::Result<()> {
    if injected(Fault::WriteMarker) {
        return Err(io::Error::other("injected marker write failure"));
    }
    let marker = recovery_marker_path(live);
    let name = match safety_copy {
        Some(copy) => copy
            .file_name()
            .ok_or_else(|| io::Error::other("the safety copy has no file name"))?
            .as_encoded_bytes(),
        None if marker.try_exists()? => return Ok(()),
        None => &[],
    };
    replace_marker(&marker, name)
}

/// Atomically replaces the marker's contents with `name`; see `write_recovery_marker`.
fn replace_marker(marker: &Path, name: &[u8]) -> io::Result<()> {
    let temporary =
        marker.with_file_name(format!("{RECOVERY_MARKER_FILE}-{}", uuid::Uuid::new_v4()));
    let written = (|| {
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)?;
        file.write_all(name)?;
        file.sync_all()?;
        fs::rename(&temporary, marker)
    })();
    let _ = fs::remove_file(&temporary);
    written?;
    #[cfg(unix)]
    if let Some(folder) = marker.parent() {
        fs::File::open(folder)?.sync_all()?;
    }
    Ok(())
}

/// Removes the marker after a successful recovery; a marker that is already gone counts as removed.
pub(super) fn remove_recovery_marker(live: &Path) -> io::Result<()> {
    if injected(Fault::RemoveMarker) {
        return Err(io::Error::other("injected marker removal failure"));
    }
    match fs::remove_file(recovery_marker_path(live)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// Removes the marker once the restore or recovery it guarded has settled, and returns whether it is gone.
///
/// If it stays, it is rewritten without a name (#286): the next launch still asks for recovery, but must not offer
/// the safety copy, since restoring it would undo the finished restore and everything done after it.
pub(super) fn clear_recovery_marker(live: &Path) -> bool {
    remove_recovery_marker(live).is_ok() || {
        let _ = replace_marker(&recovery_marker_path(live), &[]);
        false
    }
}

/// The file name the marker holds, joined to the database's folder: `Ok(None)` when there is no marker or it names
/// nothing (a plain pause), `Err` with a path-free reason when it cannot be read or names something other than a
/// bare file name.
pub(super) fn marked_safety_copy(live: &Path) -> Result<Option<PathBuf>, &'static str> {
    let marker = recovery_marker_path(live);
    let bytes = match fs::read(&marker) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("the recovery marker could not be read"),
        Ok(bytes) => bytes,
    };
    let name = std::str::from_utf8(&bytes)
        .map_err(|_| "the recovery marker does not hold a file name")?
        .trim();
    if name.is_empty() {
        return Ok(None);
    }
    let name = Path::new(name);
    if name.file_name() != Some(name.as_os_str()) {
        return Err("the recovery marker names a file outside Bottie's data folder");
    }
    Ok(Some(marker.with_file_name(name)))
}

/// The marked safety copy and its creation time when recovery can offer it (#283), or the path-free reason it cannot
/// (#287). It must carry a safety copy's name, be a plain file (a link is never followed) and pass restore validation.
pub(super) fn usable_marked_safety_copy(
    live: &Path,
) -> Result<Option<(i64, PathBuf)>, &'static str> {
    let Some(path) = marked_safety_copy(live)? else {
        return Ok(None);
    };
    let timestamp_ms = path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(safety_copy_timestamp_ms)
        .ok_or("the recovery marker does not name a pre-restore safety copy")?;
    match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err("the pre-restore safety copy is missing");
        }
        Err(_) => return Err("the pre-restore safety copy could not be read"),
        Ok(metadata) if !metadata.is_file() => {
            return Err("the pre-restore safety copy is not a plain file");
        }
        Ok(_) => {}
    }
    validate_restore_source(&path).map_err(|_| "the pre-restore safety copy failed its check")?;
    Ok(Some((timestamp_ms, path)))
}

/// Whether the marker exists. A check that itself fails counts as a marker, so a failing disk keeps the pause.
pub(super) fn recovery_marker_exists(live: &Path) -> bool {
    recovery_marker_path(live).try_exists().unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_marker_is_written_found_and_removed_beside_the_database() {
        let live = super::super::tests::test_database_path();

        assert!(!recovery_marker_exists(&live));
        write_recovery_marker(&live, None).expect("marker should be written");
        assert!(recovery_marker_exists(&live));
        assert_eq!(marked_safety_copy(&live), Ok(None));
        remove_recovery_marker(&live).expect("marker should be removed");
        assert!(!recovery_marker_exists(&live));
        remove_recovery_marker(&live).expect("a missing marker counts as removed");
    }

    #[test]
    fn the_marker_keeps_the_safety_copy_it_names_across_a_later_pause() {
        let live = super::super::tests::test_database_path();
        let safety = live.with_file_name("bottie-pre-restore-1-x.sqlite3");

        write_recovery_marker(&live, Some(&safety)).expect("marker should be written");
        write_recovery_marker(&live, None).expect("a later pause should keep the name");

        assert_eq!(marked_safety_copy(&live), Ok(Some(safety)));
    }

    #[test]
    fn a_new_restore_replaces_the_name_an_earlier_one_saved() {
        let live = super::super::tests::test_database_path();
        let earlier = live.with_file_name("bottie-pre-restore-1-x.sqlite3");
        let later = live.with_file_name("bottie-pre-restore-2-y.sqlite3");

        write_recovery_marker(&live, Some(&earlier)).expect("marker should be written");
        write_recovery_marker(&live, Some(&later)).expect("marker should be rewritten");

        assert_eq!(marked_safety_copy(&live), Ok(Some(later)));
    }

    #[test]
    fn a_marker_naming_a_path_outside_the_folder_names_no_copy() {
        let live = super::super::tests::test_database_path();
        let absolute = live.with_file_name("bottie-pre-restore-1-x.sqlite3");
        for name in [
            "../elsewhere.sqlite3",
            "sub/bottie-pre-restore-1-x.sqlite3",
            absolute.to_str().expect("test path should be UTF-8"),
        ] {
            fs::write(recovery_marker_path(&live), name).expect("marker should be written");

            assert!(marked_safety_copy(&live).is_err(), "{name}");
        }
    }

    #[test]
    fn a_marker_that_cannot_be_removed_forgets_the_safety_copy_it_named() {
        let live = super::super::tests::test_database_path();
        let safety = live.with_file_name("bottie-pre-restore-1-x.sqlite3");
        write_recovery_marker(&live, Some(&safety)).expect("marker should be written");

        let cleared = super::super::fault_seam::with_faults(&[Fault::RemoveMarker], || {
            clear_recovery_marker(&live)
        });

        assert!(!cleared);
        assert!(
            recovery_marker_exists(&live),
            "the pause must survive a relaunch"
        );
        assert_eq!(marked_safety_copy(&live), Ok(None));
        assert!(clear_recovery_marker(&live));
        assert!(!recovery_marker_exists(&live));
    }

    #[test]
    fn a_marked_copy_that_cannot_be_offered_says_why() {
        let live = super::super::tests::test_database_path();
        let unreadable_name = [0xff, 0xfe];
        fs::write(recovery_marker_path(&live), unreadable_name).expect("marker should be written");
        assert_eq!(
            usable_marked_safety_copy(&live),
            Err("the recovery marker does not hold a file name")
        );

        write_recovery_marker(&live, Some(&live.with_file_name("notes.sqlite3")))
            .expect("marker should be written");
        assert_eq!(
            usable_marked_safety_copy(&live),
            Err("the recovery marker does not name a pre-restore safety copy")
        );

        let missing = live.with_file_name(format!(
            "bottie-pre-restore-1-{}.sqlite3",
            uuid::Uuid::new_v4()
        ));
        write_recovery_marker(&live, Some(&missing)).expect("marker should be written");
        assert_eq!(
            usable_marked_safety_copy(&live),
            Err("the pre-restore safety copy is missing")
        );

        fs::write(&missing, b"not sqlite").expect("damaged copy should be written");
        assert_eq!(
            usable_marked_safety_copy(&live),
            Err("the pre-restore safety copy failed its check")
        );

        remove_recovery_marker(&live).expect("marker should be removed");
        assert_eq!(usable_marked_safety_copy(&live), Ok(None));
    }
}
