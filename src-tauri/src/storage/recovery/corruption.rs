//! The app's first look at an existing store: is it SQLite corruption, which guided recovery handles?

use std::{fs, io::ErrorKind, path::Path};

use rusqlite::{Connection, ErrorCode, OpenFlags};

use crate::storage::{
    StorageError,
    error::{log_step, sqlite_cause},
};

/// Checks an existing database without mutating it and classifies only SQLite corruption failures.
pub(super) fn existing_store_is_corrupt(path: &Path) -> Result<bool, StorageError> {
    let unreadable = |cause: String| {
        log_step("corruption check", cause);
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
        Ok(result) => Ok(result != "ok"),
        Err(error) if is_corruption_error(&error) => Ok(true),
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
