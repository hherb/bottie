//! Isolated schema migration, verified source recovery points, and journalled promotion.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};

use rusqlite::{Connection, MAIN_DB};

use super::{
    CURRENT_SCHEMA_VERSION, ConversationStore, StorageError,
    backup::{copy_database, remove_database_files_checked, remove_database_sidecars},
    error::{log_step, retry_unwritten_lines, sqlite_cause},
    migration_validation::{
        CheckFailed, SourceSnapshot, read_only_connection, schema_is_empty, schema_version,
        source_snapshot, validate_connection, validate_database, validate_source_snapshot,
    },
    staging_sweep::{remove_stale_staging_files, stale_staging_cutoff},
};

mod marker;
mod paths;

pub(super) use marker::migration_marker_path;
use marker::{PromotionMarker, marker_paths, read_marker, remove_marker, write_marker};
use paths::{candidate_path, leaf_name, parent_of, recovery_metadata, recovery_path};

const CANDIDATE_PREFIX: &str = ".bottie-migration-candidate";
const RECOVERY_DIRECTORY: &str = "migration-backups";
const RECOVERY_PREFIX: &str = "bottie-migration";
const REPLACEMENT_PREFIX: &str = ".bottie-migration-replacement";
const DISPLACED_PREFIX: &str = ".bottie-migration-displaced";
const RECOVERY_RETENTION_COUNT: usize = 2;

/// Deterministic storage fault points used only by path-backed migration tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(super) enum MigrationFault {
    /// Production behavior without an injected failure.
    None,
    /// Stop before copying the live store into an isolated candidate.
    BeforeCandidateCopy,
    /// Stop after candidate copy but before any pending migration runs.
    BeforeCandidateMigration,
    /// Stop after candidate migration but before candidate acceptance.
    AfterCandidateMigration,
    /// Reject an otherwise migrated candidate at the validation boundary.
    DuringCandidateValidation,
    /// Stop before creating the source-version recovery point.
    BeforeSafetyCopy,
    /// Reject the recovery point after its online copy completes.
    DuringSafetyCopyValidation,
    /// Fail the atomic marker write after candidate and recovery validation.
    DuringMarkerWrite,
    /// Stop after the durable promotion marker is written.
    AfterPromotionMarker,
    /// Treat the installed candidate as a failed live promotion and restore the source.
    DuringLivePromotion,
    /// Like `DuringLivePromotion`, with a recovery point damaged before the rollback reads it.
    DuringPromotionRollback,
    /// Stop after target validation but before marker and candidate cleanup.
    AfterLivePromotion,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StoreState {
    New,
    Current,
    Older(i64),
}

#[derive(Debug)]
struct RecoveryPoint {
    timestamp_ms: i64,
    path: PathBuf,
}

/// Preflights one store and stages any supported upgrade without mutating attachments.
pub(super) fn prepare_store(live: &Path, fault: MigrationFault) -> Result<(), StorageError> {
    if let Some(parent) = live.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| StorageError::migration_step("data directory", error.kind()))?;
        sweep_stale_copies(parent);
    }
    reconcile_promotion(live)?;
    match classify_store(live)? {
        StoreState::New | StoreState::Current => Ok(()),
        StoreState::Older(source_version) => staged_migration(live, source_version, fault),
    }
}

/// Removes the candidate and replacement copies that earlier starts left behind: a start that
/// failed before it could clean up, or one that was killed. Each is a full copy of the store, so
/// without this every failed start could add another (#316).
///
/// Only copies older than an hour go (see `staging_sweep`), so a start still running in another
/// process keeps its files. Nothing reads a candidate once its start has ended. Displaced files
/// are never swept: each is a previous live store, and its recovery point may be gone by now.
fn sweep_stale_copies(directory: &Path) {
    let suffixes = [
        ".sqlite3",
        ".sqlite3-journal",
        ".sqlite3-wal",
        ".sqlite3-shm",
    ];
    let cutoff = stale_staging_cutoff();
    let failed: usize = [CANDIDATE_PREFIX, REPLACEMENT_PREFIX]
        .into_iter()
        .map(|prefix| remove_stale_staging_files(directory, prefix, &suffixes, cutoff).failed)
        .sum();
    if failed > 0 {
        log_step(
            "cleanup",
            format!("{failed} stale migration copies could not be checked or removed"),
        );
    }
}

/// Removes one database copy and its SQLite sidecars. A leftover is logged but never fatal:
/// nothing depends on it being gone, yet each one can be a full copy of the store (#316).
fn discard(copy: &Path, what: &str) {
    if !remove_database_files_checked(copy) {
        log_step("cleanup", format!("a {what} file could not be removed"));
    }
    // Removing the copy may have freed the space the log needed.
    retry_unwritten_lines();
}

/// Classifies the source through read-only SQLite connections and exact ledger validation.
fn classify_store(live: &Path) -> Result<StoreState, StorageError> {
    let failed = |check: CheckFailed| StorageError::migration_step("store check", check);
    if !live.exists()
        || fs::metadata(live)
            .map_err(|error| failed(CheckFailed::io("metadata", &error)))?
            .len()
            == 0
    {
        return Ok(StoreState::New);
    }
    let connection = read_only_connection(live).map_err(failed)?;
    let version = schema_version(&connection).map_err(failed)?;
    if version == 0 && schema_is_empty(&connection).map_err(failed)? {
        return Ok(StoreState::New);
    }
    if version > CURRENT_SCHEMA_VERSION {
        log_step(
            "store check",
            format!("schema version {version} is newer than this build's {CURRENT_SCHEMA_VERSION}"),
        );
        return Err(StorageError::newer_schema());
    }
    validate_connection(&connection, version, version == CURRENT_SCHEMA_VERSION).map_err(failed)?;
    if version == CURRENT_SCHEMA_VERSION {
        Ok(StoreState::Current)
    } else {
        Ok(StoreState::Older(version))
    }
}

/// Migrates and validates an isolated candidate before journalled live promotion.
fn staged_migration(
    live: &Path,
    source_version: i64,
    fault: MigrationFault,
) -> Result<(), StorageError> {
    let operation_id = uuid::Uuid::new_v4();
    let candidate = candidate_path(live, operation_id)?;
    let source_snapshot = source_snapshot(live)
        .map_err(|failed| StorageError::migration_step("source snapshot", failed))?;
    if fault == MigrationFault::BeforeCandidateCopy {
        return Err(StorageError::migration());
    }
    if let Err(error) = copy_database(live, &candidate) {
        discard(&candidate, "candidate");
        return Err(StorageError::migration_step(
            "candidate copy",
            sqlite_cause(&error),
        ));
    }
    let candidate_store = ConversationStore {
        path: candidate.clone(),
        recovery_required: Arc::new(AtomicBool::new(false)),
    };
    let candidate_result = (|| {
        if fault == MigrationFault::BeforeCandidateMigration {
            return Err(StorageError::migration());
        }
        let mut connection = candidate_store.open_unchecked().map_err(|error| {
            StorageError::migration_step("candidate open", sqlite_cause(&error))
        })?;
        candidate_store.migrate(&mut connection)?;
        drop(connection);
        if fault == MigrationFault::AfterCandidateMigration {
            return Err(StorageError::migration());
        }
        validate_database(&candidate, CURRENT_SCHEMA_VERSION, true)
            .map_err(|failed| StorageError::migration_step("candidate check", failed))?;
        if fault == MigrationFault::DuringCandidateValidation {
            return Err(StorageError::migration_step(
                "candidate check",
                "injected fault",
            ));
        }
        validate_source_snapshot(&candidate, &source_snapshot)
            .map_err(|failed| StorageError::migration_step("candidate check", failed))
    })();
    // The open and checks above log their cause, and so does the migration runner for each step.
    if candidate_result.is_err() {
        discard(&candidate, "candidate");
        return Err(StorageError::migration());
    }
    if fault == MigrationFault::BeforeSafetyCopy {
        discard(&candidate, "candidate");
        return Err(StorageError::migration());
    }

    let recovery = match recovery_path(live, operation_id, source_version) {
        Ok(recovery) => recovery,
        Err(error) => {
            discard(&candidate, "candidate");
            return Err(error);
        }
    };
    let safety_copy_failure = match copy_database(live, &recovery) {
        Err(error) => Some(sqlite_cause(&error)),
        Ok(()) if fault == MigrationFault::DuringSafetyCopyValidation => {
            Some("injected validation fault".into())
        }
        Ok(()) => validate_database(&recovery, source_version, false)
            .and_then(|()| validate_source_snapshot(&recovery, &source_snapshot))
            .err()
            .map(|failed| failed.to_string()),
    };
    if let Some(cause) = safety_copy_failure {
        discard(&candidate, "candidate");
        discard(&recovery, "recovery point");
        return Err(StorageError::migration_step("safety copy", cause));
    }
    let marker = PromotionMarker {
        operation_id: operation_id.to_string(),
        source_version,
        target_version: CURRENT_SCHEMA_VERSION,
        candidate_file: leaf_name(&candidate)?,
        recovery_file: leaf_name(&recovery)?,
        phase: "prepared".into(),
    };
    let marker_result = if fault == MigrationFault::DuringMarkerWrite {
        Err(StorageError::migration())
    } else {
        write_marker(live, &marker)
    };
    if marker_result.is_err() {
        discard(&candidate, "candidate");
        discard(&recovery, "recovery point");
        return Err(StorageError::migration());
    }
    if fault == MigrationFault::AfterPromotionMarker {
        return Err(StorageError::migration());
    }

    let promoted = restored_and_checked(&candidate, live, || {
        validate_database(live, CURRENT_SCHEMA_VERSION, true)
            .and_then(|()| validate_source_snapshot(live, &source_snapshot))
    });
    let promotion_failure = match promoted {
        Err(cause) => Some(cause),
        Ok(()) if fault == MigrationFault::DuringLivePromotion => Some("injected fault".into()),
        Ok(()) if fault == MigrationFault::DuringPromotionRollback => {
            let _ = fs::write(&recovery, b"damaged");
            Some("injected fault".into())
        }
        Ok(()) => None,
    };
    if let Some(cause) = promotion_failure {
        let promotion_error = StorageError::migration_step("live promotion", cause);
        return rollback_failed_promotion(
            live,
            &candidate,
            &recovery,
            source_version,
            &source_snapshot,
        )
        .and(Err(promotion_error));
    }
    if fault == MigrationFault::AfterLivePromotion {
        return Err(StorageError::migration());
    }
    finish_promotion(live, &candidate)
}

/// Restores `source` over `live`, then runs `check` on the result. Returns a path-free cause
/// for the log: why the restore failed, or the check that failed (#314, #316).
fn restored_and_checked(
    source: &Path,
    live: &Path,
    check: impl FnOnce() -> Result<(), CheckFailed>,
) -> Result<(), String> {
    restore_database(source, live)
        .map_err(|cause| format!("restore into the live file: {cause}"))?;
    check().map_err(|failed| failed.to_string())
}

/// Restores a verified source recovery point after a failed live promotion. Returns `Ok` when
/// the source is back in place and the marker is gone; the caller still fails the upgrade. A
/// failed put-back logs its cause, leaves candidate and marker for the next start, and returns
/// the message that says the previous data was not put back.
pub(super) fn rollback_failed_promotion(
    live: &Path,
    candidate: &Path,
    recovery: &Path,
    source_version: i64,
    source_snapshot: &SourceSnapshot,
) -> Result<(), StorageError> {
    restored_and_checked(recovery, live, || {
        validate_database(live, source_version, false)
            .and_then(|()| validate_source_snapshot(live, source_snapshot))
    })
    .map_err(|cause| StorageError::migration_not_put_back("promotion rollback", cause))?;
    discard(candidate, "candidate");
    remove_marker(live)
}

/// Reconciles a durable marker before ordinary startup corruption classification.
pub(super) fn reconcile_promotion(live: &Path) -> Result<(), StorageError> {
    let marker_path = migration_marker_path(live);
    if !marker_path.exists() {
        return Ok(());
    }
    // Both log why they fail. The live store has not been checked yet, so do not say it was kept.
    let marker = read_marker(&marker_path).map_err(|_| StorageError::migration_unfinished())?;
    let (candidate, recovery) =
        marker_paths(live, &marker).map_err(|_| StorageError::migration_unfinished())?;
    let Err(unfinished) = validate_database(live, marker.target_version, true) else {
        return finish_promotion(live, &candidate);
    };
    // The live store is not a valid target and may be half promoted, so from here a failure
    // must not say the data was kept.
    log_step("interrupted promotion", unfinished);
    validate_database(&recovery, marker.source_version, false).map_err(|failed| {
        log_step("recovery point check", failed);
        StorageError::migration_unfinished()
    })?;
    restored_and_checked(&recovery, live, || {
        validate_database(live, marker.source_version, false)
    })
    .map_err(|cause| StorageError::migration_not_put_back("startup rollback", cause))?;
    discard(&candidate, "candidate");
    remove_marker(live)?;
    // The source is back, but this start still fails; the next one retries the upgrade.
    Err(StorageError::migration())
}

/// Removes only the exact candidate and marker, then keeps two strict recovery points.
fn finish_promotion(live: &Path, candidate: &Path) -> Result<(), StorageError> {
    discard(candidate, "candidate");
    remove_marker(live)?;
    // A failed prune is already logged. The store is migrated and valid, so an old recovery
    // point that stays must not fail this start (#316).
    let _ = prune_recovery_points(live);
    Ok(())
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

/// Lists only regular files matching the exact managed recovery-point contract.
pub(super) fn managed_recovery_points(live: &Path) -> Result<Vec<PathBuf>, StorageError> {
    let directory = parent_of(live)?.join(RECOVERY_DIRECTORY);
    if !directory.exists() {
        return Ok(Vec::new());
    }
    let mut points = fs::read_dir(directory)
        .map_err(|error| cleanup_failed("list", &error))?
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|entry| {
            let (timestamp_ms, _, _) = recovery_metadata(&entry.path())?;
            Some(RecoveryPoint {
                timestamp_ms,
                path: entry.path(),
            })
        })
        .collect::<Vec<_>>();
    points.sort_by(|left, right| {
        right
            .timestamp_ms
            .cmp(&left.timestamp_ms)
            .then_with(|| right.path.cmp(&left.path))
    });
    Ok(points.into_iter().map(|point| point.path).collect())
}

/// Retains the two newest completed managed recovery points and ignores lookalikes.
pub(super) fn prune_recovery_points(live: &Path) -> Result<(), StorageError> {
    let protected = if migration_marker_path(live).exists() {
        let marker = read_marker(&migration_marker_path(live))?;
        Some(marker_paths(live, &marker)?.1)
    } else {
        None
    };
    let mut retained = 0;
    for point in managed_recovery_points(live)? {
        if protected.as_ref() == Some(&point) {
            continue;
        }
        if retained < RECOVERY_RETENTION_COUNT {
            retained += 1;
        } else {
            fs::remove_file(point).map_err(|error| cleanup_failed("remove", &error))?;
        }
    }
    Ok(())
}

/// Logs a recovery-point clean-up step that failed, with its path-free `io::ErrorKind`.
fn cleanup_failed(operation: &str, error: &std::io::Error) -> StorageError {
    StorageError::migration_step(
        "recovery point cleanup",
        format!("{operation}: {}", error.kind()),
    )
}
