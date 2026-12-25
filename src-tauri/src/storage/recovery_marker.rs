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
    backup::{check_restore_source, safety_copy_timestamp_ms},
    error::{log_failed, log_step},
    fault_seam::{Fault, injected},
};

/// Kept beside the live database, like the attachment and generated-asset folders.
const RECOVERY_MARKER_FILE: &str = ".bottie-recovery-required";

/// The step under which a start logs why the marker pauses it, and under which a marker that could not be written
/// (`require_recovery`), cleared (`clear_recovery_marker`) or read (`recovery_marker_exists`) is logged (#326). A
/// restore logs its own marker write under `restore`, and a guided recovery an unreadable marker under its own step.
pub(super) const MARKER_STEP: &str = "recovery marker";

/// Written over a marker that could not be removed once its restore or recovery settled (#286): the live store is
/// final, so this marker pauses nothing and names no copy. A colon cannot start a safety copy's file name.
const SETTLED: &[u8] = b":settled";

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
        None if marker_contents(live)?.is_some() => return Ok(()),
        None => &[],
    };
    replace_marker(&marker, name)
}

/// Atomically replaces the marker's contents with `name`; see `write_recovery_marker`.
fn replace_marker(marker: &Path, name: &[u8]) -> io::Result<()> {
    if injected(Fault::ReplaceMarker) {
        return Err(io::Error::other("injected marker replacement failure"));
    }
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

/// Deletes the marker; a marker that is already gone counts as removed. Callers use `clear_recovery_marker`.
pub(super) fn remove_recovery_marker(live: &Path) -> io::Result<()> {
    if injected(Fault::RemoveMarker) {
        return Err(io::Error::other("injected marker removal failure"));
    }
    match fs::remove_file(recovery_marker_path(live)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// Clears the marker once the restore or recovery it guarded has settled, and returns whether the next launch will
/// start normally.
///
/// A marker that cannot be removed is marked settled (#286), atomically or else in place, which needs only write
/// access to the file: otherwise the next launch would pause a healthy store and offer the safety copy, whose restore
/// would undo the finished one and everything done after it. If all three fail, the marker stays as it was. Each
/// failure is logged (#326).
pub(super) fn clear_recovery_marker(live: &Path) -> bool {
    let marker = recovery_marker_path(live);
    let worked = |operation, result| !log_failed(MARKER_STEP, operation, result);
    worked("remove", remove_recovery_marker(live))
        || worked("mark settled", replace_marker(&marker, SETTLED))
        || worked(
            "mark settled in place",
            overwrite_marker_in_place(&marker, SETTLED),
        )
}

/// Overwrites the marker's contents without replacing the file. A crash part-way leaves an empty or partial
/// marker, which pauses the store but names no usable copy.
fn overwrite_marker_in_place(marker: &Path, contents: &[u8]) -> io::Result<()> {
    if injected(Fault::OverwriteMarker) {
        return Err(io::Error::other("injected marker overwrite failure"));
    }
    let mut file = fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(marker)?;
    file.write_all(contents)?;
    file.sync_all()
}

/// The marker's contents: `None` when there is no marker or it is settled.
fn marker_contents(live: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(recovery_marker_path(live)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Ok(bytes) if bytes == SETTLED => Ok(None),
        result => result.map(Some),
    }
}

/// The file name the marker holds, joined to the database's folder: `Ok(None)` when there is no marker, it is
/// settled or it names nothing (a plain pause), `Err` with a path-free reason when it cannot be read or names
/// something other than a bare file name.
pub(super) fn marked_safety_copy(live: &Path) -> Result<Option<PathBuf>, String> {
    let Some(bytes) = marker_contents(live).map_err(unreadable_marker)? else {
        return Ok(None);
    };
    let name = std::str::from_utf8(&bytes)
        .map_err(|_| "the recovery marker does not hold a file name")?
        .trim();
    if name.is_empty() {
        return Ok(None);
    }
    let name = Path::new(name);
    if name.file_name() != Some(name.as_os_str()) {
        return Err("the recovery marker names a file outside Bottie's data folder".into());
    }
    Ok(Some(recovery_marker_path(live).with_file_name(name)))
}

/// The marked safety copy and its creation time when recovery can offer it (#283), or the path-free reason it cannot
/// (#287). It must carry a safety copy's name, be a plain file (a link is never followed) and pass restore validation.
pub(super) fn usable_marked_safety_copy(live: &Path) -> Result<Option<(i64, PathBuf)>, String> {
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
            return Err("the pre-restore safety copy is missing".into());
        }
        Err(error) => {
            return Err(format!(
                "the pre-restore safety copy could not be read: {}",
                error.kind()
            ));
        }
        Ok(metadata) if !metadata.is_file() => {
            return Err("the pre-restore safety copy is not a plain file".into());
        }
        Ok(_) => {}
    }
    check_restore_source(&path)
        .map_err(|failed| format!("the pre-restore safety copy failed its check: {failed}"))?;
    Ok(Some((timestamp_ms, path)))
}

fn unreadable_marker(error: io::Error) -> String {
    format!("the recovery marker could not be read: {}", error.kind())
}

/// Why the marker pauses the store, for the failure log (#326), or `None` when there is none or it is settled. A read
/// that itself fails counts as a marker, so a failing disk keeps the pause.
pub(super) fn recovery_marker_pause(live: &Path) -> Option<String> {
    match marker_contents(live) {
        Ok(None) => None,
        Ok(Some(name)) if name.is_empty() => Some("an earlier session paused the store".into()),
        Ok(Some(_)) => Some("a restore did not finish, or could not be undone".into()),
        Err(error) => Some(unreadable_marker(error)),
    }
}

/// Whether a marker pauses the store; see `recovery_marker_pause`. Logs a marker that cannot be read (#326): the
/// restore commands only compare this answer, so the reason for a pause they did not expect would otherwise be lost.
pub(super) fn recovery_marker_exists(live: &Path) -> bool {
    match marker_contents(live) {
        Ok(contents) => contents.is_some(),
        Err(error) => {
            log_step(MARKER_STEP, unreadable_marker(error));
            true
        }
    }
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

            assert_eq!(
                marked_safety_copy(&live),
                Err("the recovery marker names a file outside Bottie's data folder".into()),
                "{name}"
            );
        }
    }

    #[test]
    fn a_marker_that_cannot_be_removed_is_settled_atomically_or_in_place() {
        use super::super::fault_seam::with_faults;
        let live = super::super::tests::test_database_path();
        let safety = live.with_file_name("bottie-pre-restore-1-x.sqlite3");
        for faults in [
            &[Fault::RemoveMarker][..],
            &[Fault::RemoveMarker, Fault::ReplaceMarker],
        ] {
            write_recovery_marker(&live, Some(&safety)).expect("marker should be written");

            assert!(
                with_faults(faults, || clear_recovery_marker(&live)),
                "{faults:?}"
            );
            assert!(
                !recovery_marker_exists(&live),
                "{faults:?}: a settled marker pauses nothing"
            );
            assert_eq!(marked_safety_copy(&live), Ok(None), "{faults:?}");
        }

        write_recovery_marker(&live, None).expect("a later pause should be written");
        assert!(
            recovery_marker_exists(&live),
            "a pause replaces a settled marker"
        );
        assert!(clear_recovery_marker(&live));
        assert!(!recovery_marker_exists(&live));
    }

    #[test]
    fn a_marker_that_cannot_be_settled_says_so_and_keeps_its_name() {
        let live = super::super::tests::test_database_path();
        let safety = live.with_file_name("bottie-pre-restore-1-x.sqlite3");
        write_recovery_marker(&live, Some(&safety)).expect("marker should be written");

        let faults = [
            Fault::RemoveMarker,
            Fault::ReplaceMarker,
            Fault::OverwriteMarker,
        ];
        let cleared =
            super::super::fault_seam::with_faults(&faults, || clear_recovery_marker(&live));

        assert!(!cleared);
        assert_eq!(marked_safety_copy(&live), Ok(Some(safety)));
    }

    #[test]
    fn a_marked_copy_that_cannot_be_offered_says_why() {
        let live = super::super::tests::test_database_path();
        let unreadable_name = [0xff, 0xfe];
        fs::write(recovery_marker_path(&live), unreadable_name).expect("marker should be written");
        assert_eq!(
            usable_marked_safety_copy(&live),
            Err("the recovery marker does not hold a file name".into())
        );

        write_recovery_marker(&live, Some(&live.with_file_name("notes.sqlite3")))
            .expect("marker should be written");
        assert_eq!(
            usable_marked_safety_copy(&live),
            Err("the recovery marker does not name a pre-restore safety copy".into())
        );

        let missing = live.with_file_name(format!(
            "bottie-pre-restore-1-{}.sqlite3",
            uuid::Uuid::new_v4()
        ));
        write_recovery_marker(&live, Some(&missing)).expect("marker should be written");
        assert_eq!(
            usable_marked_safety_copy(&live),
            Err("the pre-restore safety copy is missing".into())
        );

        fs::write(&missing, b"not sqlite").expect("damaged copy should be written");
        assert_eq!(
            usable_marked_safety_copy(&live),
            Err(
                "the pre-restore safety copy failed its check: quick_check: Error code 26: file is not a database"
                    .into()
            )
        );

        remove_recovery_marker(&live).expect("marker should be removed");
        assert_eq!(usable_marked_safety_copy(&live), Ok(None));
    }
}
