//! Replacing an earlier manual backup: where its `-wal`, `-shm` and `-journal` files (its sidecars) wait while the
//! new backup takes its place, and what becomes of the ones a backup left there (#333).
//!
//! A sidecar that waits is named `.bottie-earlier-backup-<uuid>-<stamp>.sqlite3<ending>`. The stamp says which backup
//! the file belongs to and what that backup looked like then, so a later backup into the folder can tell whether
//! that backup is still there unchanged.

use std::{
    ffi::OsStr,
    fs, io,
    io::ErrorKind,
    path::{Path, PathBuf},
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
/// The name says which file of that length and time the backup is, as a copy made in Finder has both. It is hashed so
/// the stamp has one length: a long backup name would otherwise make a file name that the file system refuses. It is
/// hashed in lower case, because a volume that ignores case can list the backup in another case than the save
/// dialog gave.
fn stamp(file_name: &OsStr, length: u64, modified_ns: u64) -> String {
    let name = file_name.to_string_lossy().to_lowercase();
    let name = format!("{:x}", Sha256::digest(name));
    format!("{}-{length:016x}-{modified_ns:016x}", &name[..STAMP_DIGITS])
}

/// The stamp of the file at `path` as it is now.
fn stamp_of(path: &Path) -> io::Result<String> {
    let metadata = fs::metadata(path)?;
    // A time before 1970 counts as 1970, here and when the file is looked for again.
    let modified = metadata
        .modified()?
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    Ok(stamp(
        path.file_name().unwrap_or_default(),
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
    // Only the characters of a stamp, so it can be cut at any digit.
    let is_stamp = stamp.len() == STAMP_LENGTH
        && stamp
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() || byte == b'-');
    (is_stamp && DATABASE_SIDECAR_SUFFIXES.contains(&suffix)).then_some((stamp, suffix))
}

/// Renames a finished backup into place, over any earlier backup there.
///
/// SQLite would replay a WAL or journal left from the earlier file into the new backup, so one that stays fails the
/// backup (#323). They can also hold commits that are nowhere else in the earlier backup, so they are only moved aside
/// until the new backup is in place, and go back if it cannot take that place (#327).
pub(super) fn install_backup(staging: &Path, destination: &Path) -> Result<(), StorageError> {
    let stamp = match stamp_of(destination) {
        Ok(stamp) => stamp,
        // No earlier backup: no file ever has this stamp, so sidecars left aside are removed.
        Err(error) if error.kind() == ErrorKind::NotFound => "0".repeat(STAMP_LENGTH),
        // Sidecars moved aside under a stamp that is not their backup's would be removed, not put back.
        Err(error) => {
            return Err(StorageError::backup_because(format!(
                "examining the earlier backup: {}",
                error.kind()
            )));
        }
    };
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
    // The new backup is complete, and nothing reads these files under their new names. The next backup into this
    // folder settles one that stays.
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

/// How many sidecars [`settle_sidecars_left_aside`] had to leave where they were.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct LeftAside {
    /// Not put back beside their backup, or the folder could not be examined to find it. They can hold commits.
    pub(crate) kept: usize,
    /// No longer needed, and not removed.
    pub(crate) not_removed: usize,
}

/// Deals with the sidecars that backups into the folder of `destination` moved aside and left there: Bottie was
/// killed before the new backup took its place, or a file could not be put back or removed (#333). Returns how many
/// it had to leave again.
///
/// A file goes back when its backup is still in the folder with the same length and time: that backup lacks the
/// commits in it. Any other file is removed, because its backup was replaced, changed or taken away, and SQLite would
/// replay the file into whatever database it is put beside. An -shm file holds no data and is always removed. Where
/// a sidecar with content is already beside the backup, that one is newer: it stays and the file left aside is
/// removed. An empty one holds nothing and is replaced.
///
/// Nothing is removed on a guess: while a file in the folder cannot be examined, a file whose backup was not found
/// stays and is counted.
///
/// Call before a backup to `destination`, never during one.
// shortcut: a second Bottie that is replacing a backup in this folder at this instant gets the earlier sidecars put
// back under it, and SQLite replays them into its new backup (#323); this needs a lock if two running instances
// become supported (see `STALE_STAGING_AGE`).
pub(crate) fn settle_sidecars_left_aside(destination: &Path) -> LeftAside {
    let folder = backup_directory(destination);
    let mut left = LeftAside::default();
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) => {
            // The staging sweep counts a folder that cannot be listed.
            let operation = "list the folder for files that a backup left aside";
            log_failed("backup", operation, Err(error));
            return left;
        }
    };
    let mut asides = Vec::new();
    let mut others = Vec::new();
    // Why the folder's other files are not all known, if they are not.
    let mut unexamined = None;
    for entry in entries {
        match entry {
            Ok(entry) => match entry.file_name().to_str() {
                Some(name) if aside_name_parts(name).is_some() => asides.push(name.to_owned()),
                _ => others.push(entry.path()),
            },
            Err(error) => unexamined = Some(error.kind()),
        }
    }
    if asides.is_empty() {
        return left;
    }
    let others: Vec<(String, PathBuf)> = others
        .into_iter()
        .filter_map(|path| match stamp_of(&path) {
            Ok(stamp) => Some((stamp, path)),
            // Gone since the folder was listed.
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => {
                unexamined = Some(error.kind());
                None
            }
        })
        .collect();
    for name in &asides {
        let Some((stamp, suffix)) = aside_name_parts(name) else {
            continue;
        };
        let aside = folder.join(&name[..name.len() - suffix.len()]);
        let backup = backup_of(stamp, suffix, &others, unexamined);
        let (verb, settled) = match backup {
            Ok(Some(backup)) => (
                "put back",
                move_database(&aside, backup, &[suffix], Fault::PutBack),
            ),
            Ok(None) => ("remove", remove_sidecar(&aside, suffix)),
            Err(kind) => ("find the backup of", Err(kind.into())),
        };
        let operation = format!("{verb} an earlier {suffix} file that a backup left aside");
        if !log_failed("backup", &operation, settled) {
            // The log is the only trace that a backup was interrupted here.
            log_step("backup", format!("{operation}: done"));
        } else if backup == Ok(None) {
            left.not_removed += 1;
        } else {
            left.kept += 1;
        }
    }
    left
}

/// The backup among `others`, the folder's files with their stamps, that a sidecar left aside goes back to. `None`
/// when the sidecar is to be removed, and the reason when that cannot be told.
fn backup_of<'a>(
    stamp: &str,
    suffix: &str,
    others: &'a [(String, PathBuf)],
    unexamined: Option<ErrorKind>,
) -> Result<Option<&'a Path>, ErrorKind> {
    if suffix == "-shm" {
        return Ok(None);
    }
    let (name, length_and_time) = stamp.split_at(STAMP_DIGITS);
    let unchanged = |(found, _): &&(String, PathBuf)| found.ends_with(length_and_time);
    let mut named = others
        .iter()
        .filter(|(found, _)| found.starts_with(name))
        .peekable();
    // A file of the backup's name that looks different is the backup, replaced or changed. Only without one can the
    // backup be under another name: the user renamed it, or the folder spells its name another way.
    let backup = if named.peek().is_some() {
        named.find(unchanged)
    } else {
        others.iter().find(unchanged)
    };
    let Some((_, backup)) = backup else {
        // The backup can be the file that could not be examined.
        return unexamined.map_or(Ok(None), Err);
    };
    match fs::metadata(with_suffix(backup, suffix)) {
        Ok(there) if there.len() > 0 => Ok(None),
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error.kind()),
        _ => Ok(Some(backup)),
    }
}

/// Diagnostic text for sidecars that [`settle_sidecars_left_aside`] had to leave, or `None` when it left none.
///
/// Not the staging warning: such a file can hold commits of a backup. It names no file, because Recent diagnostics
/// may not hold a name from the user's folder.
pub(crate) fn sidecars_left_aside_warning(left: &LeftAside) -> Option<String> {
    let left = [
        (
            left.kept,
            "that can hold changes of an earlier backup could not be put back beside it",
        ),
        (
            left.not_removed,
            "that are no longer needed could not be removed",
        ),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, what)| format!("{count} hidden {EARLIER_BACKUP_PREFIX} file(s) {what}"))
    .collect::<Vec<_>>();
    (!left.is_empty()).then(|| {
        format!(
            "{}; the next backup into that folder tries again",
            left.join("; ")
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
        // A volume that ignores case can list the backup in another case than the one it was saved under.
        let other_case = OsStr::new("Bottie-Backup.SQLITE3");
        assert_eq!(same, stamp(other_case, 4096, 1_766_000_000_000_000_000));
        // A copy made in Finder has the length and time of its original.
        let copy = stamp(OsStr::new("copy.sqlite3"), 4096, 1_766_000_000_000_000_000);
        assert_ne!(same, copy);
        assert_eq!(same[STAMP_DIGITS..], copy[STAMP_DIGITS..]);
        assert_ne!(same, stamp(name, 8192, 1_766_000_000_000_000_000));
        assert_ne!(same, stamp(name, 4096, 1_766_000_000_000_000_001));
    }

    #[test]
    fn the_warning_names_the_count_and_the_files_only_when_something_was_left() {
        assert_eq!(sidecars_left_aside_warning(&LeftAside::default()), None);
        let left = LeftAside {
            kept: 2,
            not_removed: 1,
        };
        assert_eq!(
            sidecars_left_aside_warning(&left).as_deref(),
            Some(
                "2 hidden .bottie-earlier-backup file(s) that can hold changes of an earlier backup could not be \
                 put back beside it; 1 hidden .bottie-earlier-backup file(s) that are no longer needed could not \
                 be removed; the next backup into that folder tries again"
            )
        );
        let litter = LeftAside {
            kept: 0,
            not_removed: 1,
        };
        assert_eq!(
            sidecars_left_aside_warning(&litter).as_deref(),
            Some(
                "1 hidden .bottie-earlier-backup file(s) that are no longer needed could not be removed; the next \
                 backup into that folder tries again"
            )
        );
    }

    /// The fault seam only fails the WAL's way back, so the text for a journal that stayed too is pinned here.
    #[test]
    fn each_file_that_stayed_aside_is_named_to_the_user_and_only_its_ending_is_logged() {
        let aside = Path::new("/folder/.bottie-earlier-backup-id-stamp.sqlite3");
        let kept = [
            ("-wal", ErrorKind::PermissionDenied),
            ("-journal", ErrorKind::Other),
        ];

        let error = kept_aside("permission denied", aside, &kept);

        for hidden in [
            "hidden file .bottie-earlier-backup-id-stamp.sqlite3-wal, to be renamed",
            "hidden file .bottie-earlier-backup-id-stamp.sqlite3-journal, to be renamed",
        ] {
            assert!(error.message.contains(hidden), "{error:?}");
        }
        assert!(
            error.log_text().ends_with(
                "permission denied; not put back: -wal (permission denied), -journal (other error)"
            ),
            "{error:?}"
        );
        assert!(!error.log_text().contains(EARLIER_BACKUP_PREFIX));
    }

    /// Its sidecars would wait under a stamp that is not its own, and the next backup would remove them.
    #[cfg(unix)]
    #[test]
    fn a_backup_over_an_earlier_one_that_cannot_be_examined_fails_before_it_moves_anything() {
        let folder = std::env::temp_dir().join(format!("bottie-storage-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&folder).expect("folder should be created");
        fs::write(folder.join("file"), b"").expect("file should be written");
        // A file is not a folder, so nothing under it can be examined, and it is not simply absent either.
        let destination = folder.join("file").join("backup.sqlite3");

        let error = install_backup(&folder.join("staging"), &destination)
            .expect_err("the backup should not go on");

        assert!(
            error.log_text().contains("examining the earlier backup: "),
            "{error:?}"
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
        let stamped = |stamp: &str| {
            format!(
                "{EARLIER_BACKUP_PREFIX}-67e55044-10b1-426f-9247-bb680e5fe0c8-{stamp}.sqlite3-wal"
            )
        };
        assert_eq!(aside_name_parts(&stamped(&stamp[1..])), None, "short");
        assert_eq!(aside_name_parts(&stamped(&"g".repeat(50))), None);
        // Fifty bytes, and the sixteenth is not where a character starts.
        let foreign = format!("{}é{}", "0".repeat(15), "0".repeat(33));
        assert_eq!(aside_name_parts(&stamped(&foreign)), None);
    }
}
