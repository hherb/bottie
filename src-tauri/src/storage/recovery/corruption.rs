//! The app's first look at an existing store: is it SQLite corruption, which guided recovery handles?

use std::{fs, io::ErrorKind, path::Path};

use rusqlite::{Connection, ErrorCode, OpenFlags};

use crate::storage::{
    StorageError,
    error::{log_step, sqlite_cause},
};

/// Checks an existing database without mutating it and classifies only SQLite corruption failures.
///
/// Logs what it found: the user only sees that the store is paused, and damage that `quick_check` lists, a file that is
/// not a database and a malformed one need telling apart afterwards (#326).
pub(super) fn existing_store_is_corrupt(path: &Path) -> Result<bool, StorageError> {
    let log = |cause: String| log_step("corruption check", cause);
    let unreadable = |cause: String| {
        log(cause);
        StorageError::internal()
    };
    // Only "not found" means there is no store yet; any other failure would hide one (#319).
    let metadata = match fs::metadata(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        metadata => metadata.map_err(|error| unreadable(error.kind().to_string()))?,
    };
    if metadata.len() == 0 {
        return Ok(false);
    }
    let quick_check = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).and_then(
        |connection| {
            connection.pragma_query_value::<String, _>(None, "quick_check", |row| row.get(0))
        },
    );
    match quick_check {
        Ok(result) if result == "ok" => Ok(false),
        // Not the result itself: it can name a table or an index.
        Ok(_) => {
            log("quick_check found damage".to_owned());
            Ok(true)
        }
        Err(error) if is_corruption_error(&error) => {
            log(sqlite_cause(&error));
            Ok(true)
        }
        Err(error) => Err(unreadable(sqlite_cause(&error))),
    }
}

/// Returns whether SQLite explicitly classified an operation as corruption or a non-database file.
fn is_corruption_error(error: &rusqlite::Error) -> bool {
    matches!(
        error,
        rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error {
                code: ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase,
                ..
            },
            _
        )
    )
}
