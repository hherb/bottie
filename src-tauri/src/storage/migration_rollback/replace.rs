//! Puts one database in place of another: SQLite's online restore first, then copy and rename.

use std::{fs, path::Path};

use rusqlite::{Connection, MAIN_DB};

use super::{DISPLACED_PREFIX, REPLACEMENT_PREFIX};
use crate::storage::{
    backup::{copy_database, remove_database_files_checked, remove_database_sidecars},
    error::{log_step, retry_unwritten_lines, sqlite_cause},
    migration_validation::CheckFailed,
};

/// Removes one database copy and its SQLite sidecars. A leftover is logged but never fatal:
/// nothing depends on it being gone, yet each one can be a full copy of the store (#316).
pub(super) fn discard(copy: &Path, what: &str) {
    if !remove_database_files_checked(copy) {
        log_step("cleanup", format!("a {what} file could not be removed"));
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
    let Err(online) = Connection::open(destination)
        .and_then(|mut live| live.restore(MAIN_DB, source, None::<fn(rusqlite::backup::Progress)>))
    else {
        return Ok(());
    };
    replace_database(source, destination).map_err(|replacement| {
        format!(
            "online restore: {}; replacement {replacement}",
            sqlite_cause(&online)
        )
    })
}

/// Replaces the destination with a copy of the source on the same volume: copy, move the old
/// file aside, move the copy in. The error names the step that failed and its path-free cause.
fn replace_database(source: &Path, destination: &Path) -> Result<(), String> {
    let parent = destination.parent().ok_or("copy: no parent folder")?;
    let operation_id = uuid::Uuid::new_v4();
    let replacement = parent.join(format!("{REPLACEMENT_PREFIX}-{operation_id}.sqlite3"));
    let displaced = parent.join(format!("{DISPLACED_PREFIX}-{operation_id}.sqlite3"));
    if let Err(error) = copy_database(source, &replacement) {
        discard(&replacement, "replacement");
        return Err(format!("copy: {}", sqlite_cause(&error)));
    }
    // SQLite would replay a leftover WAL into the database installed beside it (#279).
    if !remove_database_sidecars(destination) {
        discard(&replacement, "replacement");
        return Err("sidecars: could not be removed".into());
    }
    let displaced_live = destination.exists();
    if displaced_live && let Err(error) = fs::rename(destination, &displaced) {
        discard(&replacement, "replacement");
        return Err(format!("move aside: {}", error.kind()));
    }
    if let Err(error) = fs::rename(&replacement, destination) {
        discard(&replacement, "replacement");
        let install = format!("install: {}", error.kind());
        if displaced_live && let Err(put_back) = fs::rename(&displaced, destination) {
            // The live path is now empty, so the log must say where the previous file went.
            return Err(format!(
                "{install}; the previous file could not be moved back ({}) and is kept as a \
                 {DISPLACED_PREFIX} file beside the store",
                put_back.kind()
            ));
        }
        return Err(install);
    }
    discard(&displaced, "displaced store");
    Ok(())
}
