//! Puts one database in place of another: SQLite's online restore first, then copy and rename.

use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use rusqlite::{
    Connection,
    backup::{Backup, StepResult},
};

use super::{DISPLACED_PREFIX, REPLACEMENT_PREFIX};
use crate::storage::{
    backup::remove_database_files_checked,
    error::{log_step, retry_unwritten_lines, sqlite_cause},
    fault_seam::{Fault, injected, unless_injected},
    migration_validation::{CheckFailed, read_only_connection, schema_version},
};

/// Removes one database copy and its SQLite sidecars. A leftover is logged but never fatal:
/// nothing depends on it being gone, yet each one can be a full copy of the store (#316).
pub(super) fn discard(copy: &Path, what: &str) {
    if let Err(error) = remove_database_files_checked(copy) {
        log_step(
            "cleanup",
            format!("a {what} file could not be removed: {}", error.kind()),
        );
    }
    // Removing the copy may have freed the space the log needed.
    retry_unwritten_lines();
}

/// Restores `source` over `live`, then runs `check` on the result. Returns a path-free cause
/// for the log: why the restore failed, or the check that failed (#314, #316).
pub(super) fn restored_and_checked(
    source: &Path,
    live: &Path,
    check: impl FnOnce() -> Result<(), CheckFailed>,
) -> Result<(), String> {
    restore_database(source, live)
        .map_err(|cause| format!("restore into the live file: {cause}"))?;
    check().map_err(|failed| failed.to_string())
}

/// Restores a source database into one destination through SQLite's online backup API, and falls
/// back to `replace_database` when that fails, as it does for a destination SQLite cannot open.
/// The error is a path-free cause for the log that names both attempts (#316).
fn restore_database(source: &Path, destination: &Path) -> Result<(), String> {
    // Not `Connection::restore`: it would create a missing source and restore an empty database.
    let Err(online) = copy_store(source, destination) else {
        return Ok(());
    };
    replace_database(source, destination)
        .map_err(|replacement| format!("online restore: {online}; replacement {replacement}"))?;
    log_step(
        "restore into the live file",
        format!("online restore: {online}; a replacement copy was installed instead"),
    );
    Ok(())
}

/// Replaces the destination with a copy of the source on the same volume: copy, move the old
/// store aside, move the copy in. The error names the step that failed and its path-free cause.
///
/// The old store's WAL or journal goes aside with it. SQLite would replay a leftover one into the new
/// database (#279), and the old store may need it back: it can hold commits that are nowhere else
/// in that store (#319).
fn replace_database(source: &Path, destination: &Path) -> Result<(), String> {
    let parent = destination.parent().ok_or("copy: no parent folder")?;
    let operation_id = uuid::Uuid::new_v4();
    let replacement = parent.join(format!("{REPLACEMENT_PREFIX}-{operation_id}.sqlite3"));
    let displaced = parent.join(format!("{DISPLACED_PREFIX}-{operation_id}.sqlite3"));
    if let Err(cause) = copy_store(source, &replacement) {
        discard(&replacement, "replacement");
        return Err(format!("copy: {cause}"));
    }
    let installed = move_database(destination, &displaced, &MAIN_FILE_FIRST, Fault::MoveAside)
        .map_err(|error| format!("move aside: {}", error.kind()))
        .and_then(|()| {
            install(&replacement, destination).map_err(|error| format!("install: {}", error.kind()))
        });
    if let Err(failure) = installed {
        discard(&replacement, "replacement");
        if let Err(put_back) =
            move_database(&displaced, destination, &MAIN_FILE_LAST, Fault::PutBack)
        {
            // The live main file is now missing, so the log must say where the previous one went.
            return Err(format!(
                "{failure}; the previous file could not be moved back ({}) and is kept as a \
                 {DISPLACED_PREFIX} file beside the store",
                put_back.kind()
            ));
        }
        // Only its -shm is left aside.
        discard(&displaced, "displaced store");
        return Err(failure);
    }
    discard(&displaced, "displaced store");
    Ok(())
}

/// The files of one database, in the order to move them away. With `MAIN_FILE_LAST` for the way
/// back, the main file is never at its place without its own WAL, whatever step fails: a store
/// without its WAL can read as valid and still lack commits.
const MAIN_FILE_FIRST: [&str; 4] = ["", "-journal", "-wal", "-shm"];
/// The -shm stays aside: SQLite rebuilds it, so it must not keep the main file from going back.
const MAIN_FILE_LAST: [&str; 3] = ["-journal", "-wal", ""];

/// Renames each file of a database in `order` and stops at the first failure. A file that is not
/// there is skipped. A test can make the WAL's rename fail by arming `wal_fault`.
fn move_database(from: &Path, to: &Path, order: &[&str], wal_fault: Fault) -> std::io::Result<()> {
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

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    name.into()
}

/// Copies a database, including commits still in its WAL. The error is a path-free cause (#319):
/// `source:` when the source could not be opened or read, `destination:` when the destination
/// could not be opened, and `copy:` for a failure while the pages moved, which can come from either.
pub(super) fn copy_store(source: &Path, destination: &Path) -> Result<(), String> {
    // SQLite opens a file without reading it, so read something before blaming anything else.
    let connection = read_only_connection(source)
        .and_then(|connection| schema_version(&connection).map(|_| connection))
        .map_err(|failed| format!("source: {failed}"))?;
    let mut target = Connection::open(destination)
        .map_err(|error| format!("destination: {}", sqlite_cause(&error)))?;
    // One step of -1 copies every page; Busy or Locked is a failure, not a wait that could hang.
    match Backup::new(&connection, &mut target).and_then(|backup| backup.step(-1)) {
        Ok(StepResult::Done) => Ok(()),
        Ok(unfinished) => Err(format!("copy: {unfinished:?}")),
        Err(error) => Err(format!("copy: {}", sqlite_cause(&error))),
    }
}

/// Renames the replacement into place; a test can make this step fail.
fn install(replacement: &Path, destination: &Path) -> std::io::Result<()> {
    unless_injected(Fault::InstallReplacement, || {
        fs::rename(replacement, destination)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{ConversationStore, fault_seam::with_faults, tests::test_database_path};

    /// A database at `path` whose only row is still in its WAL, as a killed Bottie leaves one.
    fn store_with_row_in_wal(path: &Path) {
        let origin = path.with_file_name("origin.sqlite3");
        let connection = Connection::open(&origin).expect("origin should open");
        connection
            .execute_batch(
                "PRAGMA journal_mode = WAL; CREATE TABLE notes (body TEXT);
                 PRAGMA wal_checkpoint(TRUNCATE); INSERT INTO notes VALUES ('only in the WAL');",
            )
            .expect("origin should fill");
        // Copied while the origin is open: closing it would move the row into the main file.
        for suffix in ["", "-wal"] {
            fs::copy(with_suffix(&origin, suffix), with_suffix(path, suffix))
                .expect("store file should copy");
        }
    }

    /// Tries to replace `live` with another database while `faults` are armed.
    fn failed_replacement(live: &Path, faults: &[Fault]) -> String {
        let source = live.with_file_name("source.sqlite3");
        Connection::open(&source)
            .and_then(|connection| connection.execute_batch("CREATE TABLE other (body TEXT)"))
            .expect("source should create");
        with_faults(faults, || replace_database(&source, live))
            .expect_err("the replacement should fail")
    }

    /// The row of the store at `path`, which survives only together with its WAL.
    fn row_in_wal(path: &Path) -> String {
        Connection::open(path)
            .expect("the previous store should open")
            .query_row("SELECT body FROM notes", [], |row| row.get(0))
            .expect("a commit that was only in the WAL should survive")
    }

    /// The names of the replacement and displaced files beside `live`.
    fn files_left_beside(live: &Path) -> Vec<String> {
        let mut names: Vec<String> =
            fs::read_dir(live.parent().expect("store should have a parent"))
                .expect("folder should list")
                .map(|entry| entry.expect("entry should read").file_name())
                .map(|name| name.display().to_string())
                .filter(|name| name.starts_with(".bottie-migration-"))
                .collect();
        names.sort();
        names
    }

    #[test]
    fn a_replacement_does_not_inherit_the_previous_stores_rollback_journal() {
        let live = test_database_path();
        fs::write(&live, b"damaged").expect("store should write");
        fs::write(with_suffix(&live, "-journal"), b"stale").expect("journal should write");
        let source = live.with_file_name("source.sqlite3");
        drop(ConversationStore::initialize(source.clone()).expect("source should initialize"));

        replace_database(&source, &live).expect("the replacement should install");

        assert!(!with_suffix(&live, "-journal").exists());
    }

    #[test]
    fn a_failed_install_puts_the_previous_store_back_with_its_wal() {
        let live = test_database_path();
        store_with_row_in_wal(&live);
        // SQLite rebuilds this one, so it does not go back.
        fs::write(with_suffix(&live, "-shm"), b"").expect("shared memory file should write");

        let failure = failed_replacement(&live, &[Fault::InstallReplacement]);

        assert_eq!(failure, "install: other error");
        assert_eq!(row_in_wal(&live), "only in the WAL");
        assert_eq!(files_left_beside(&live), Vec::<String>::new());
    }

    #[test]
    fn a_store_that_cannot_move_aside_whole_stays_in_place() {
        let live = test_database_path();
        store_with_row_in_wal(&live);

        // The main file has moved by the time its WAL cannot.
        let failure = failed_replacement(&live, &[Fault::MoveAside]);

        assert_eq!(failure, "move aside: other error");
        assert_eq!(row_in_wal(&live), "only in the WAL");
        assert_eq!(files_left_beside(&live), Vec::<String>::new());
    }

    /// The previous store is then nowhere but aside, so it must stay there, whole, and the cause
    /// must say so.
    #[test]
    fn a_store_that_cannot_be_put_back_stays_aside_with_its_wal() {
        let live = test_database_path();
        store_with_row_in_wal(&live);

        let failure = failed_replacement(&live, &[Fault::InstallReplacement, Fault::PutBack]);

        assert!(
            failure.starts_with("install: other error; the previous file could not be moved back"),
            "{failure}"
        );
        assert!(failure.contains(DISPLACED_PREFIX), "{failure}");
        assert!(!live.exists());
        let left = files_left_beside(&live);
        assert_eq!(left.len(), 2, "{left:?}");
        assert!(left[0].starts_with(DISPLACED_PREFIX) && left[0].ends_with(".sqlite3"));
        assert_eq!(left[1], format!("{}-wal", left[0]));
        assert_eq!(
            row_in_wal(&live.with_file_name(&left[0])),
            "only in the WAL"
        );
    }

    /// Without its WAL a store can read as valid and still lack commits, so a put-back that cannot
    /// return the WAL must leave the main file aside too.
    #[test]
    fn a_store_is_not_put_back_without_its_wal() {
        let live = test_database_path();
        let displaced = live.with_file_name("displaced.sqlite3");
        store_with_row_in_wal(&displaced);
        // A file cannot be renamed over a folder.
        fs::create_dir(with_suffix(&live, "-wal")).expect("blocker should create");

        move_database(&displaced, &live, &MAIN_FILE_LAST, Fault::PutBack)
            .expect_err("the WAL should not move");

        assert!(!live.exists());
        assert!(displaced.exists());
    }
}
