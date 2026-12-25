//! Writes the files that a staged backup carries into new content folders.

use std::{fs, io::Write, path::Path};

use rusqlite::{Connection, OpenFlags};

use super::{
    ATTACHMENT_TABLE, BLOB_DIRECTORY, DERIVATIVE_TABLE, GENERATED_ASSET_TABLE,
    NORMALIZED_DIRECTORY, StorageError, content_path, generated_content_path, sqlite_cause,
    table_exists, validate_portable_payload, validation::verify_bytes,
};
use crate::storage::{
    fault_seam::{Fault, injected, unless_injected},
    restore_staging::no_parent_folder,
};

/// The backup's payload could not be read.
fn unreadable(error: rusqlite::Error) -> StorageError {
    StorageError::invalid_backup().because(format!("payload: {}", sqlite_cause(&error)))
}

/// A file of the payload could not be written to disk. No safety copy exists yet, so this must not return `restore()`,
/// which promises one (#325).
fn unpack_failed(error: std::io::Error) -> StorageError {
    StorageError::restore_not_started(error.kind()).because(format!("unpack: {}", error.kind()))
}

/// Writes one unpacked file and syncs it, as attaching a file does: the restore deletes the previous files, so a
/// power loss must not leave the new ones empty (#327).
fn write_unpacked_file(path: &Path, bytes: &[u8]) -> Result<(), StorageError> {
    let parent = path.parent().ok_or_else(|| no_parent_folder("unpack"))?;
    fs::create_dir_all(parent)
        .and_then(|()| {
            unless_injected(Fault::UnpackFiles, || {
                let mut file = fs::File::create(path)?;
                file.write_all(bytes)?;
                file.sync_all()
            })
        })
        .map_err(unpack_failed)
}

/// Rehydrates a verified portable payload into new application-private content roots.
pub(in crate::storage) fn extract_portable_payload(
    database: &Path,
    attachment_destination: &Path,
    generated_asset_destination: &Path,
) -> Result<bool, StorageError> {
    if injected(Fault::ReadStagedCopy) {
        return Err(StorageError::invalid_backup().because("payload: injected failure"));
    }
    let connection = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(unreadable)?;
    if !validate_portable_payload(&connection)? {
        return Ok(false);
    }
    fs::create_dir(attachment_destination).map_err(unpack_failed)?;
    let result = (|| {
        extract_table(
            &connection,
            ATTACHMENT_TABLE,
            attachment_destination,
            BLOB_DIRECTORY,
            false,
        )?;
        extract_table(
            &connection,
            DERIVATIVE_TABLE,
            attachment_destination,
            NORMALIZED_DIRECTORY,
            true,
        )?;
        if table_exists(&connection, GENERATED_ASSET_TABLE).map_err(unreadable)? {
            fs::create_dir(generated_asset_destination).map_err(unpack_failed)?;
            extract_generated_assets(&connection, generated_asset_destination)?;
        }
        Ok(true)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(attachment_destination);
        let _ = fs::remove_dir_all(generated_asset_destination);
    }
    result
}

/// Extracts one trusted portable table to deterministic hash-sharded native paths.
fn extract_table(
    connection: &Connection,
    table: &str,
    root: &Path,
    directory: &str,
    has_format: bool,
) -> Result<(), StorageError> {
    let query = if has_format {
        format!("SELECT sha256, format, byte_size, content FROM {table} ORDER BY sha256")
    } else {
        format!("SELECT sha256, NULL, byte_size, content FROM {table} ORDER BY sha256")
    };
    let mut statement = connection.prepare(&query).map_err(unreadable)?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, Vec<u8>>(3)?,
            ))
        })
        .map_err(unreadable)?;
    for row in rows {
        let (sha256, format, byte_size, bytes) = row.map_err(unreadable)?;
        verify_bytes(&bytes, &sha256, byte_size)?;
        let path = content_path(root, directory, &sha256, format.as_deref())?;
        write_unpacked_file(&path, &bytes)?;
    }
    Ok(())
}

/// Extracts verified generated PNGs to their fixed hash-sharded content paths.
fn extract_generated_assets(connection: &Connection, root: &Path) -> Result<(), StorageError> {
    let mut statement = connection
        .prepare(&format!(
            "SELECT sha256, byte_size, content FROM {GENERATED_ASSET_TABLE} ORDER BY sha256"
        ))
        .map_err(unreadable)?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, Vec<u8>>(2)?,
            ))
        })
        .map_err(unreadable)?;
    for row in rows {
        let (sha256, byte_size, bytes) = row.map_err(unreadable)?;
        verify_bytes(&bytes, &sha256, byte_size)?;
        let path = generated_content_path(root, &sha256)?;
        write_unpacked_file(&path, &bytes)?;
    }
    Ok(())
}
