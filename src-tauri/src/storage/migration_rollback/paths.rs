//! Pure path and filename rules for migration candidates and recovery points.

use std::{
    fs,
    path::{Path, PathBuf},
};

use super::{CANDIDATE_PREFIX, RECOVERY_DIRECTORY, RECOVERY_PREFIX};
use crate::storage::{StorageError, now_ms};

/// Accepts one UTF-8 filename component without parent, root, or traversal syntax.
pub(super) fn is_strict_leaf(value: &str) -> bool {
    let path = Path::new(value);
    path.components().count() == 1 && path.file_name().and_then(|name| name.to_str()) == Some(value)
}

/// The folder that holds the store, where its candidate, marker and recovery folder also live.
pub(super) fn parent_of(live: &Path) -> Result<&Path, StorageError> {
    live.parent()
        .ok_or_else(|| StorageError::migration_step("store path", "no parent folder"))
}

/// Builds one same-directory candidate path from its operation identity.
pub(super) fn candidate_path(
    live: &Path,
    operation_id: uuid::Uuid,
) -> Result<PathBuf, StorageError> {
    Ok(parent_of(live)?.join(candidate_file_name(operation_id)))
}

/// Builds the strict candidate leaf name.
pub(super) fn candidate_file_name(operation_id: uuid::Uuid) -> String {
    format!("{CANDIDATE_PREFIX}-{operation_id}.sqlite3")
}

/// Builds one source-version recovery path inside the dedicated managed directory.
pub(super) fn recovery_path(
    live: &Path,
    operation_id: uuid::Uuid,
    source_version: i64,
) -> Result<PathBuf, StorageError> {
    let directory = parent_of(live)?.join(RECOVERY_DIRECTORY);
    fs::create_dir_all(&directory)
        .map_err(|error| StorageError::migration_step("recovery directory", error.kind()))?;
    // The clock fails only when it is set before 1970.
    let created_at_ms =
        now_ms().map_err(|_| StorageError::migration_step("recovery point name", "clock"))?;
    Ok(directory.join(format!(
        "{RECOVERY_PREFIX}-{created_at_ms}-{operation_id}-v{source_version}.sqlite3"
    )))
}

/// Returns a native-only leaf filename without permitting directory traversal.
pub(super) fn leaf_name(path: &Path) -> Result<String, StorageError> {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(ToOwned::to_owned)
        .ok_or_else(|| StorageError::migration_step("store path", "a file name is not UTF-8"))
}

/// Parses only exact managed migration recovery filenames.
pub(super) fn recovery_metadata(path: &Path) -> Option<(i64, uuid::Uuid, i64)> {
    let name = path.file_name()?.to_str()?;
    let body = name
        .strip_prefix(&format!("{RECOVERY_PREFIX}-"))?
        .strip_suffix(".sqlite3")?;
    let version_at = body.rfind("-v")?;
    let source_version = body[(version_at + 2)..].parse().ok()?;
    let timestamp_and_id = &body[..version_at];
    let id_at = timestamp_and_id.find('-')?;
    let timestamp_ms = timestamp_and_id[..id_at].parse().ok()?;
    let operation_id = uuid::Uuid::parse_str(&timestamp_and_id[(id_at + 1)..]).ok()?;
    Some((timestamp_ms, operation_id, source_version))
}
