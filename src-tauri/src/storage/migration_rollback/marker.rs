//! The promotion marker: a small journal file that says a live promotion is under way.

use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::{
    RECOVERY_DIRECTORY,
    paths::{candidate_file_name, is_strict_leaf, recovery_metadata},
};
use crate::storage::{CURRENT_SCHEMA_VERSION, StorageError};

const MARKER_FILE: &str = ".bottie-migration-promotion.json";
const MARKER_TEMP_PREFIX: &str = ".bottie-migration-marker";
const MARKER_MAX_BYTES: u64 = 4 * 1_024;

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct PromotionMarker {
    pub(super) operation_id: String,
    pub(super) source_version: i64,
    pub(super) target_version: i64,
    pub(super) candidate_file: String,
    pub(super) recovery_file: String,
    pub(super) phase: String,
}

/// Returns the fixed marker path so startup corruption classification can reconcile it first.
pub(in crate::storage) fn migration_marker_path(live: &Path) -> PathBuf {
    live.parent()
        .unwrap_or_else(|| Path::new("."))
        .join(MARKER_FILE)
}

/// Writes one bounded marker through a same-directory synced temporary file and rename.
pub(super) fn write_marker(live: &Path, marker: &PromotionMarker) -> Result<(), StorageError> {
    let path = migration_marker_path(live);
    let temporary = path.with_file_name(format!("{MARKER_TEMP_PREFIX}-{}", uuid::Uuid::new_v4()));
    let bytes = serde_json::to_vec(marker).map_err(|_| StorageError::migration())?;
    if bytes.len() as u64 > MARKER_MAX_BYTES {
        return Err(StorageError::migration());
    }
    let result = (|| {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        fs::rename(&temporary, &path)?;
        Ok::<(), std::io::Error>(())
    })();
    let _ = fs::remove_file(&temporary);
    result.map_err(|error| StorageError::migration_step("promotion marker", error.kind()))
}

/// Loads a strict bounded promotion marker without accepting extra fields.
pub(super) fn read_marker(path: &Path) -> Result<PromotionMarker, StorageError> {
    let mut file = File::open(path).map_err(|_| StorageError::migration())?;
    if file
        .metadata()
        .map_err(|_| StorageError::migration())?
        .len()
        > MARKER_MAX_BYTES
    {
        return Err(StorageError::migration());
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|_| StorageError::migration())?;
    serde_json::from_slice(&bytes).map_err(|_| StorageError::migration())
}

/// Removes the fixed promotion marker after a target or source has validated.
pub(super) fn remove_marker(live: &Path) -> Result<(), StorageError> {
    let marker = migration_marker_path(live);
    if marker.exists() {
        fs::remove_file(marker).map_err(|_| StorageError::migration())?;
    }
    Ok(())
}

/// Resolves and validates the two strict managed leaf names inside a marker.
pub(super) fn marker_paths(
    live: &Path,
    marker: &PromotionMarker,
) -> Result<(PathBuf, PathBuf), StorageError> {
    let operation_id =
        uuid::Uuid::parse_str(&marker.operation_id).map_err(|_| StorageError::migration())?;
    // A previous build left an older target: finish or roll it back, not lock out for good.
    if marker.target_version > CURRENT_SCHEMA_VERSION
        || marker.source_version < 1
        || marker.source_version >= marker.target_version
        || marker.phase != "prepared"
        || !is_strict_leaf(&marker.candidate_file)
        || !is_strict_leaf(&marker.recovery_file)
        || marker.candidate_file != candidate_file_name(operation_id)
        || recovery_metadata(Path::new(&marker.recovery_file))
            .is_none_or(|(_, id, version)| id != operation_id || version != marker.source_version)
    {
        return Err(StorageError::migration());
    }
    let parent = live.parent().ok_or_else(StorageError::migration)?;
    Ok((
        parent.join(&marker.candidate_file),
        parent.join(RECOVERY_DIRECTORY).join(&marker.recovery_file),
    ))
}
