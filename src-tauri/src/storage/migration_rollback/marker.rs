//! The promotion marker: a small journal file that says a live promotion is under way.

use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::{
    RECOVERY_DIRECTORY,
    paths::{candidate_file_name, is_strict_leaf, parent_of, recovery_metadata},
};
use crate::storage::{CURRENT_SCHEMA_VERSION, StorageError};

const MARKER_FILE: &str = ".bottie-migration-promotion.json";
pub(super) const MARKER_TEMP_PREFIX: &str = ".bottie-migration-marker";
const MARKER_MAX_BYTES: u64 = 4 * 1_024;
/// The step every marker failure is logged under, followed by what failed and its cause (#316).
const STEP: &str = "promotion marker";

/// Logs a failed marker file operation with its `io::ErrorKind`, which never names a path.
fn failed(operation: &'static str) -> impl Fn(std::io::Error) -> StorageError {
    move |error| StorageError::migration_step(STEP, format!("{operation}: {}", error.kind()))
}

/// Logs a marker larger than any Bottie writes.
fn too_large(operation: &str) -> StorageError {
    StorageError::migration_step(
        STEP,
        format!("{operation}: larger than {MARKER_MAX_BYTES} bytes"),
    )
}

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
    let bytes = serde_json::to_vec(marker)
        .map_err(|_| StorageError::migration_step(STEP, "write: not serializable"))?;
    if bytes.len() as u64 > MARKER_MAX_BYTES {
        return Err(too_large("write"));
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
    // One that stays is removed by a later start (`sweep_stale_copies`).
    let _ = fs::remove_file(&temporary);
    result.map_err(failed("write"))
}

/// Whether a promotion is marked as under way. A marker that cannot be looked up is a failure, not
/// "no marker": the start would then treat a half-promoted store as a normal one (#319).
///
/// The failure is `internal`, not `migration`: no update was tried and the store was not looked at,
/// so nothing says that the conversations were kept.
pub(super) fn marker_exists(live: &Path) -> Result<bool, StorageError> {
    migration_marker_path(live).try_exists().map_err(|error| {
        drop(failed("check")(error));
        StorageError::internal()
    })
}

/// Loads a strict bounded promotion marker without accepting extra fields.
pub(super) fn read_marker(path: &Path) -> Result<PromotionMarker, StorageError> {
    let mut file = File::open(path).map_err(failed("read"))?;
    if file.metadata().map_err(failed("read"))?.len() > MARKER_MAX_BYTES {
        return Err(too_large("read"));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(failed("read"))?;
    // Only serde's category (Syntax, Data or Eof): its message can quote the file's content.
    serde_json::from_slice(&bytes).map_err(|error| {
        StorageError::migration_step(STEP, format!("parse: {:?}", error.classify()))
    })
}

/// Removes the fixed promotion marker after a target or source has validated.
pub(super) fn remove_marker(live: &Path) -> Result<(), StorageError> {
    match fs::remove_file(migration_marker_path(live)) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(failed("remove")(error)),
        _ => Ok(()),
    }
}

/// Resolves and validates the two strict managed leaf names inside a marker.
pub(super) fn marker_paths(
    live: &Path,
    marker: &PromotionMarker,
) -> Result<(PathBuf, PathBuf), StorageError> {
    let operation_id = uuid::Uuid::parse_str(&marker.operation_id)
        .map_err(|_| StorageError::migration_step(STEP, "operation id is not a UUID"))?;
    // Each rule the marker must keep, with the text logged for the first one it breaks.
    let rules = [
        // A previous build left an older target: finish or roll it back, not lock out for good.
        (
            marker.target_version > CURRENT_SCHEMA_VERSION,
            "target version is newer than this build",
        ),
        (
            marker.source_version < 1 || marker.source_version >= marker.target_version,
            "source version is out of range",
        ),
        (marker.phase != "prepared", "phase is not prepared"),
        (
            !is_strict_leaf(&marker.candidate_file) || !is_strict_leaf(&marker.recovery_file),
            "a file name is not a plain leaf",
        ),
        (
            marker.candidate_file != candidate_file_name(operation_id),
            "candidate name does not match the operation",
        ),
        (
            recovery_metadata(Path::new(&marker.recovery_file)).is_none_or(|(_, id, version)| {
                id != operation_id || version != marker.source_version
            }),
            "recovery name does not match the operation",
        ),
    ];
    if let Some((_, broken_rule)) = rules.iter().find(|(broken, _)| *broken) {
        return Err(StorageError::migration_step(STEP, broken_rule));
    }
    let parent = parent_of(live)?;
    Ok((
        parent.join(&marker.candidate_file),
        parent.join(RECOVERY_DIRECTORY).join(&marker.recovery_file),
    ))
}
