//! Replacing an earlier manual backup: where its `-wal`, `-shm` and `-journal` files (its sidecars) wait while the
//! new backup takes its place, and what becomes of the ones a backup left there (#333).
//!
//! A sidecar that waits is named `.bottie-earlier-backup-<uuid>-<stamp>.sqlite3<ending>`. The stamp says which backup
//! the file belongs to and what that backup looked like then, so a later backup into the folder can tell whether
//! that backup is still there unchanged.

use std::{
    ffi::{OsStr, OsString},
    fs,
    io::ErrorKind,
    path::Path,
    time::UNIX_EPOCH,
};

use sha2::{Digest, Sha256};

use super::StorageError;
use super::backup::backup_directory;
use super::database_files::{
    DATABASE_SIDECAR_SUFFIXES, move_database, remove_database_sidecars, remove_sidecar, with_suffix,
};
use super::error::{log_failed, log_step};
use super::fault_seam::{Fault, injected};

/// Starts the name of an earlier backup's sidecar while it waits. The staging sweep does not match it by age;
/// [`settle_sidecars_left_aside`] decides by its stamp.
pub(super) const EARLIER_BACKUP_PREFIX: &str = ".bottie-earlier-backup";
const UUID_LENGTH: usize = 36;
/// The hex digits of each of a stamp's three numbers.
const STAMP_DIGITS: usize = 16;
/// Three numbers, joined by `-`.
const STAMP_LENGTH: usize = 3 * STAMP_DIGITS + 2;

/// Identifies one state of one backup file: the start of its name's SHA-256, its length, and when it was last
/// modified in nanoseconds since 1970.
///
/// Length and time stand in for the content, because comparing whole backups would cost too much for a case this
/// rare. Two backups of one length, written within one step of the file system's clock, share them.
///
/// The name only chooses between files of one length and time, which are copies of one backup. It is hashed so the
/// stamp has one length: a long backup name would otherwise make a file name that the file system refuses.
fn stamp(file_name: &OsStr, length: u64, modified_ns: u64) -> String {
    let name = format!("{:x}", Sha256::digest(file_name.as_encoded_bytes()));
    format!("{}-{length:016x}-{modified_ns:016x}", &name[..STAMP_DIGITS])
}

/// The stamp of the file at `path` as it is now, or `None` when it cannot be examined, as when it is not there.
fn stamp_of(path: &Path) -> Option<String> {
    let metadata = fs::metadata(path).ok()?;
    let modified = metadata.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some(stamp(
        path.file_name()?,
        metadata.len(),
        modified.as_nanos() as u64,
    ))
}

/// The stamp and the sidecar ending in the name of a file that was moved aside. `None` for any other name, also one
/// without a stamp, as builds before #333 wrote: nothing says where such a file belongs.
fn aside_name_parts(name: &str) -> Option<(&str, &str)> {
    let (stem, suffix) = name
        .strip_prefix(EARLIER_BACKUP_PREFIX)?
        .split_once(".sqlite3")?;
    // `-<uuid>-` comes before the stamp.
    let stamp = stem.get(UUID_LENGTH + 2..)?;
    (stamp.len() == STAMP_LENGTH && DATABASE_SIDECAR_SUFFIXES.contains(&suffix))
        .then_some((stamp, suffix))
}

/// Renames a finished backup into place, over any earlier backup there.
///
/// SQLite would replay a WAL or journal left from the earlier file into the new backup, so one that stays fails the
/// backup (#323). They can also hold commits that are nowhere else in the earlier backup, so they are only moved aside
/// until the new backup is in place, and go back if it cannot take that place (#327).
pub(super) fn install_backup(staging: &Path, destination: &Path) -> Result<(), StorageError> {
    // Without an earlier backup there, no file ever has this stamp, so sidecars left aside are removed.
    let stamp = stamp_of(destination).unwrap_or_else(|| "0".repeat(STAMP_LENGTH));
    // Not a staging name: the sweep must never delete a file by its age that could not be put back.
    let aside = backup_directory(destination).join(format!(
        "{EARLIER_BACKUP_PREFIX}-{}-{stamp}.sqlite3",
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
    .and_then(|()| {
        if injected(Fault::KillBackupInstall) {
            panic!("injected kill before the backup takes its place");
        }
        fs::rename(staging, destination).map_err(|error| error.kind().to_string())
    });
    if let Err(failure) = installed {
        // Each is tried, so one that will not move does not keep the other aside (#333).
        let kept: Vec<(&str, ErrorKind)> = ["-wal", "-journal"]
            .into_iter()
            .filter_map(|suffix| {
                let put_back = move_database(&aside, destination, &[suffix], Fault::PutBack);
                put_back.err().map(|error| (suffix, error.kind()))
            })
            .collect();
        // The -shm is deleted, not put back: SQLite rebuilds it.
        log_failed(
            "backup",
            "remove an earlier -shm file",
            remove_sidecar(&aside, "-shm"),
        );
        return Err(if kept.is_empty() {
            StorageError::backup_because(failure)
        } else {
            kept_aside(&failure, &aside, &kept)
        });
    }
    // The new backup is complete, and nothing reads these files under their new names. One that stays is removed by
    // the next backup into this folder.
    log_failed(
        "backup",
        "remove an earlier -wal, -shm or -journal file",
        remove_database_sidecars(&aside),
    );
    Ok(())
}

/// The failure of a backup that also left sidecars of the earlier backup aside, each with why it did not go back.
///
/// The message names each hidden file, so the user can find it. The cause for the log names only the endings: the
/// log may not hold a file name from the user's folder.
fn kept_aside(failure: &str, aside: &Path, kept: &[(&str, ErrorKind)]) -> StorageError {
    let aside = aside.file_name().unwrap_or_default().to_string_lossy();
    let files: Vec<String> = kept
        .iter()
        .map(|(suffix, kind)| {
            format!(
                "the earlier backup's {suffix} file could not be put back ({kind}) and is kept in the same folder \
                 as the hidden file {aside}{suffix}, to be renamed to the backup's name followed by {suffix}"
            )
        })
        .collect();
    let endings: Vec<String> = kept
        .iter()
        .map(|(suffix, kind)| format!("{suffix} ({kind})"))
        .collect();
    StorageError::backup_because(format!(
        "{failure}; {}; the next backup into that folder tries again",
        files.join("; ")
    ))
    .because(format!("{failure}; not put back: {}", endings.join(", ")))
}

/// Deals with the sidecars that backups into `folder` moved aside and left there: Bottie was killed before the new
/// backup took its place, or a file could not be put back or removed (#333). Returns how many it had to leave again.
///
/// A file goes back when its backup is still in the folder with the same length and time: that backup lacks the
/// commits in it. Any other file is removed, because its backup was replaced, changed or taken away, and SQLite would
/// replay the file into whatever database it is put beside. An -shm file holds no data and is removed. A sidecar
/// that is already beside the backup is newer and is never replaced.
///
/// The backup's name is not required to match. The folder can report it in another case or spelling than the save
/// dialog gave, as on a volume that ignores case, and removing the file then would lose commits of an unchanged
/// backup. The name only chooses between copies of one backup, which have its length and time.
///
/// Call before a backup to `destination`, never during one.
// shortcut: a second Bottie that is replacing a backup in this folder at this instant gets its sidecars back too
// early; this needs a lock if two running instances become supported (see `STALE_STAGING_AGE`).
pub(crate) fn settle_sidecars_left_aside(destination: &Path) -> usize {
    let folder = backup_directory(destination);
    // The staging sweep counts a folder that cannot be listed.
    let Ok(entries) = fs::read_dir(folder) else {
        return 0;
    };
    let names: Vec<OsString> = entries.flatten().map(|entry| entry.file_name()).collect();
    let mut left = 0;
    for name in names.iter().filter_map(|name| name.to_str()) {
        let Some((stamp, suffix)) = aside_name_parts(name) else {
            continue;
        };
        let aside = folder.join(&name[..name.len() - suffix.len()]);
        // The files that look as the backup did, each with its own stamp.
        let length_and_time = &stamp[STAMP_DIGITS..];
        let unchanged: Vec<_> = names
            .iter()
            .map(|other| folder.join(other))
            .filter_map(|other| Some((stamp_of(&other)?, other)))
            .filter(|(found, _)| found.ends_with(length_and_time))
            .collect();
        let goes_back_to = unchanged
            .iter()
            .find(|(found, _)| found == stamp)
            .or(unchanged.first())
            .map(|(_, backup)| backup)
            .filter(|backup| suffix != "-shm" && !with_suffix(backup, suffix).exists());
        let (verb, settled) = match goes_back_to {
            Some(backup) => (
                "put back",
                move_database(&aside, backup, &[suffix], Fault::PutBack),
            ),
            None => ("remove", remove_sidecar(&aside, suffix)),
        };
        let operation = format!("{verb} an earlier {suffix} file that a backup left aside");
        if log_failed("backup", &operation, settled) {
            left += 1;
        } else {
            // The log is the only trace that a backup was interrupted here.
            log_step("backup", format!("{operation}: done"));
        }
    }
    left
}

/// Diagnostic text for sidecars that [`settle_sidecars_left_aside`] had to leave, or `None` when it left none.
///
/// Not the staging warning: such a file can hold commits of a backup, and the user may have to move it by hand.
pub(crate) fn sidecars_left_aside_warning(left: usize) -> Option<String> {
    (left > 0).then(|| {
        format!(
            "{left} hidden {EARLIER_BACKUP_PREFIX} file(s) that an interrupted backup left could not be put back \
             beside their backup or removed; the next backup into that folder tries again"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stamp_tells_backups_apart_by_length_and_time_and_copies_by_name() {
        let name = OsStr::new("bottie-backup.sqlite3");
        let same = stamp(name, 4096, 1_766_000_000_000_000_000);

        assert_eq!(same.len(), STAMP_LENGTH);
        assert_eq!(same, stamp(name, 4096, 1_766_000_000_000_000_000));
        // A copy made in Finder has the length and time of its original.
        let copy = stamp(OsStr::new("copy.sqlite3"), 4096, 1_766_000_000_000_000_000);
        assert_ne!(same, copy);
        assert_eq!(same[STAMP_DIGITS..], copy[STAMP_DIGITS..]);
        assert_ne!(same, stamp(name, 8192, 1_766_000_000_000_000_000));
        assert_ne!(same, stamp(name, 4096, 1_766_000_000_000_000_001));
    }

    #[test]
    fn the_warning_names_the_count_and_the_files_only_when_something_was_left() {
        assert_eq!(sidecars_left_aside_warning(0), None);
        assert_eq!(
            sidecars_left_aside_warning(2).as_deref(),
            Some(
                "2 hidden .bottie-earlier-backup file(s) that an interrupted backup left could not be put back \
                 beside their backup or removed; the next backup into that folder tries again"
            )
        );
    }

    #[test]
    fn only_a_stamped_sidecar_name_has_parts() {
        let stamp = stamp(OsStr::new("bottie-backup.sqlite3"), 4096, 1);
        let name = |ending: &str| {
            format!(
                "{EARLIER_BACKUP_PREFIX}-67e55044-10b1-426f-9247-bb680e5fe0c8-{stamp}.sqlite3{ending}"
            )
        };

        assert_eq!(
            aside_name_parts(&name("-wal")),
            Some((stamp.as_str(), "-wal"))
        );
        assert_eq!(aside_name_parts(&name("")), None, "the main file");
        assert_eq!(aside_name_parts(&name("-wal.bak")), None);
        assert_eq!(
            aside_name_parts(
                ".bottie-earlier-backup-67e55044-10b1-426f-9247-bb680e5fe0c8.sqlite3-wal"
            ),
            None,
            "no stamp"
        );
        assert_eq!(aside_name_parts("bottie-backup.sqlite3-wal"), None);
    }
}
