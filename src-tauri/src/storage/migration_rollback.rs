//! Isolated schema migration, verified source recovery points, and journalled promotion.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};

use rusqlite::{Connection, MAIN_DB};

use super::{
    CURRENT_SCHEMA_VERSION, ConversationStore, StorageError,
    backup::{copy_database, remove_database_files},
    error::sqlite_cause,
    migration_validation::{
        CheckFailed, SourceSnapshot, read_only_connection, schema_is_empty, schema_version,
        source_snapshot, validate_connection, validate_database, validate_source_snapshot,
    },
};

mod marker;
mod paths;

pub(super) use marker::migration_marker_path;
use marker::{PromotionMarker, marker_paths, read_marker, remove_marker, write_marker};
use paths::{candidate_path, leaf_name, recovery_metadata, recovery_path};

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
        fs::create_dir_all(parent).map_err(|_| StorageError::migration())?;
    }
    reconcile_promotion(live)?;
    match classify_store(live)? {
        StoreState::New | StoreState::Current => Ok(()),
        StoreState::Older(source_version) => staged_migration(live, source_version, fault),
    }
}

/// Classifies the source through read-only SQLite connections and exact ledger validation.
fn classify_store(live: &Path) -> Result<StoreState, StorageError> {
    if !live.exists()
        || fs::metadata(live)
            .map_err(|_| StorageError::migration())?
            .len()
            == 0
    {
        return Ok(StoreState::New);
    }
    let failed = |check: CheckFailed| StorageError::migration_step("store check", check);
    let connection = read_only_connection(live).map_err(failed)?;
    let version = schema_version(&connection).map_err(failed)?;
    if version == 0 && schema_is_empty(&connection).map_err(failed)? {
        return Ok(StoreState::New);
    }
    if version > CURRENT_SCHEMA_VERSION {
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
        remove_database_files(&candidate);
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
            return Err(StorageError::migration());
        }
        validate_source_snapshot(&candidate, &source_snapshot)
            .map_err(|failed| StorageError::migration_step("candidate check", failed))
    })();
    // The open and checks above log their cause, and so does the migration runner for each step.
    if candidate_result.is_err() {
        remove_database_files(&candidate);
        return Err(StorageError::migration());
    }
    if fault == MigrationFault::BeforeSafetyCopy {
        remove_database_files(&candidate);
        return Err(StorageError::migration());
    }

    let recovery = match recovery_path(live, operation_id, source_version) {
        Ok(recovery) => recovery,
        Err(error) => {
            remove_database_files(&candidate);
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
        remove_database_files(&candidate);
        remove_database_files(&recovery);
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
        remove_database_files(&candidate);
        remove_database_files(&recovery);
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
/// for the log: the restore step, or the check that failed (#314).
fn restored_and_checked(
    source: &Path,
    live: &Path,
    check: impl FnOnce() -> Result<(), CheckFailed>,
) -> Result<(), String> {
    restore_database(source, live).map_err(|_| "restore into the live file".to_owned())?;
    check().map_err(|failed| failed.to_string())
}

/// Restores a verified source recovery point after a failed live promotion. Returns `Ok` when
/// the source is back in place and the candidate and marker are gone; the caller still fails
/// the upgrade. A failed put-back logs its cause and leaves both for the next start.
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
    .map_err(|cause| StorageError::migration_step("promotion rollback", cause))?;
    remove_database_files(candidate);
    remove_marker(live)
}

/// Reconciles a durable marker before ordinary startup corruption classification.
pub(super) fn reconcile_promotion(live: &Path) -> Result<(), StorageError> {
    let marker_path = migration_marker_path(live);
    if !marker_path.exists() {
        return Ok(());
    }
    let marker = read_marker(&marker_path)?;
    let (candidate, recovery) = marker_paths(live, &marker)?;
    let Err(unfinished) = validate_database(live, marker.target_version, true) else {
        return finish_promotion(live, &candidate);
    };
    validate_database(&recovery, marker.source_version, false)
        .map_err(|failed| StorageError::migration_step("recovery point check", failed))?;
    restored_and_checked(&recovery, live, || {
        validate_database(live, marker.source_version, false)
    })
    .map_err(|cause| StorageError::migration_step("startup rollback", cause))?;
    remove_database_files(&candidate);
    remove_marker(live)?;
    // The source is back, but this start still fails; the next one retries the upgrade.
    Err(StorageError::migration_step(
        "interrupted promotion",
        unfinished,
    ))
}

/// Removes only the exact candidate and marker, then keeps two strict recovery points.
fn finish_promotion(live: &Path, candidate: &Path) -> Result<(), StorageError> {
    remove_database_files(candidate);
    remove_marker(live)?;
    prune_recovery_points(live)?;
    Ok(())
}

/// Restores a source database into one destination through SQLite's online backup API.
fn restore_database(source: &Path, destination: &Path) -> Result<(), StorageError> {
    if Connection::open(destination)
        .and_then(|mut live| live.restore(MAIN_DB, source, None::<fn(rusqlite::backup::Progress)>))
        .is_ok()
    {
        return Ok(());
    }
    replace_database(source, destination)
}

/// Falls back to a same-volume replacement when SQLite cannot open the damaged destination.
fn replace_database(source: &Path, destination: &Path) -> Result<(), StorageError> {
    let parent = destination.parent().ok_or_else(StorageError::migration)?;
    let operation_id = uuid::Uuid::new_v4();
    let replacement = parent.join(format!("{REPLACEMENT_PREFIX}-{operation_id}.sqlite3"));
    let displaced = parent.join(format!("{DISPLACED_PREFIX}-{operation_id}.sqlite3"));
    copy_database(source, &replacement).map_err(|_| StorageError::migration())?;
    remove_sidecars(destination);
    let displaced_live = destination.exists();
    if displaced_live && fs::rename(destination, &displaced).is_err() {
        remove_database_files(&replacement);
        return Err(StorageError::migration());
    }
    if fs::rename(&replacement, destination).is_err() {
        if displaced_live {
            let _ = fs::rename(&displaced, destination);
        }
        remove_database_files(&replacement);
        return Err(StorageError::migration());
    }
    remove_database_files(&displaced);
    Ok(())
}

/// Removes only the WAL and shared-memory files associated with one exact database.
fn remove_sidecars(database: &Path) {
    for suffix in ["-wal", "-shm"] {
        let mut sidecar = database.as_os_str().to_os_string();
        sidecar.push(suffix);
        let _ = fs::remove_file(PathBuf::from(sidecar));
    }
}

/// Lists only regular files matching the exact managed recovery-point contract.
pub(super) fn managed_recovery_points(live: &Path) -> Result<Vec<PathBuf>, StorageError> {
    let directory = live
        .parent()
        .ok_or_else(StorageError::migration)?
        .join(RECOVERY_DIRECTORY);
    if !directory.exists() {
        return Ok(Vec::new());
    }
    let mut points = fs::read_dir(directory)
        .map_err(|_| StorageError::migration())?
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
            fs::remove_file(point).map_err(|_| StorageError::migration())?;
        }
    }
    Ok(())
}
