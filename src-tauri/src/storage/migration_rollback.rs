//! Isolated schema migration, verified source recovery points, and journalled promotion.

use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};

use super::{
    CURRENT_SCHEMA_VERSION, ConversationStore, StorageError,
    backup::RESTORE_STAGING_FILE_PREFIX,
    error::{log_step, sqlite_cause},
    migration_validation::{
        CheckFailed, SourceSnapshot, read_only_connection, schema_is_empty, schema_version,
        source_snapshot, validate_connection, validate_database, validate_source_snapshot,
    },
    staging_sweep::{remove_stale_staging_files, stale_staging_cutoff},
};

mod lock;
mod marker;
mod paths;
mod replace;

use lock::lock_store;
pub(super) use marker::migration_marker_path;
use marker::{
    MARKER_TEMP_PREFIX, PromotionMarker, marker_exists, marker_paths, read_marker, remove_marker,
    write_marker,
};
use paths::{candidate_path, leaf_name, parent_of, recovery_metadata, recovery_path};
use replace::{copy_store, discard, restored_and_checked};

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
    }
    let _lock = lock_store(live);
    if let Some(parent) = live.parent() {
        sweep_stale_copies(parent);
    }
    reconcile_marked_promotion(live)?;
    match classify_store(live)? {
        StoreState::New | StoreState::Current => Ok(()),
        StoreState::Older(source_version) => staged_migration(live, source_version, fault),
    }
}

/// Removes the candidate and replacement copies that earlier starts left behind: a start that
/// failed before it could clean up, or one that was killed. Each is a full copy of the store, so
/// without this every failed start could add another (#316). It also removes the temporary
/// marker files that a killed marker write left (#319).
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
    let failed: usize = [
        (CANDIDATE_PREFIX, &suffixes[..]),
        (REPLACEMENT_PREFIX, &suffixes[..]),
        // A marker that was being written; its name has no extension.
        (MARKER_TEMP_PREFIX, &[""]),
    ]
    .into_iter()
    .map(|(prefix, suffixes)| {
        remove_stale_staging_files(directory, prefix, suffixes, cutoff).failed
    })
    .sum();
    if failed > 0 {
        log_step(
            "cleanup",
            format!("{failed} stale migration copies could not be checked or removed"),
        );
    }
}

/// Classifies the source through read-only SQLite connections and exact ledger validation.
fn classify_store(live: &Path) -> Result<StoreState, StorageError> {
    let failed = |check: CheckFailed| StorageError::migration_step("store check", check);
    // Only "not found" means there is no store yet; any other failure would hide one (#319).
    let metadata = match fs::metadata(live) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(StoreState::New),
        metadata => metadata.map_err(|error| failed(CheckFailed::io("metadata", &error)))?,
    };
    if metadata.len() == 0 {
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
    if let Err(cause) = copy_store(live, &candidate) {
        discard(&candidate, "candidate");
        return Err(StorageError::migration_step("candidate copy", cause));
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
    let safety_copy_failure = match copy_store(live, &recovery) {
        Err(cause) => Some(cause),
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
    // Before the rotation in `finish_promotion`, which would count them.
    discard_superseded_points(live, &recovery);
    finish_promotion(live, &candidate)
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
    discard_superseded_points(live, recovery);
    discard(candidate, "candidate");
    remove_marker(live)
}

/// Reconciles a durable marker before ordinary startup corruption classification.
pub(super) fn reconcile_promotion(live: &Path) -> Result<(), StorageError> {
    // Without a marker there is nothing to lock for, and on a first start no folder to lock in.
    if !marker_exists(live)? {
        return Ok(());
    }
    let _lock = lock_store(live);
    reconcile_marked_promotion(live)
}

/// Finishes or undoes a marked promotion. The caller holds the store lock: without it, the marker
/// may belong to a promotion that another process still has under way.
fn reconcile_marked_promotion(live: &Path) -> Result<(), StorageError> {
    if !marker_exists(live)? {
        return Ok(());
    }
    // Both log why they fail. The live store has not been checked yet, so do not say it was kept.
    let marker = read_marker(&migration_marker_path(live))
        .map_err(|_| StorageError::migration_unfinished())?;
    let (candidate, recovery) =
        marker_paths(live, &marker).map_err(|_| StorageError::migration_unfinished())?;
    let Err(unfinished) = validate_database(live, marker.target_version, true) else {
        // Checked again: the start that made the recovery point was killed, and it must be good
        // before it replaces the earlier ones.
        match validate_database(&recovery, marker.source_version, false) {
            Ok(()) => discard_superseded_points(live, &recovery),
            Err(failed) => log_step("recovery point check", failed),
        }
        return finish_promotion(live, &candidate);
    };
    // The live store is not a valid target and may be half promoted, so from here a failure
    // must not say the data was kept.
    log_step("interrupted promotion", unfinished);
    if let Err(failed) = validate_database(&recovery, marker.source_version, false) {
        log_step("recovery point check", failed);
        // The promotion may never have touched the live store. If it is still a valid source,
        // nothing has to be put back, so a bad recovery point must not lock the user out (#319).
        if let Err(not_the_source) = validate_database(live, marker.source_version, false) {
            log_step(
                "interrupted promotion",
                format!("the live store is not the intact source: {not_the_source}"),
            );
            return Err(StorageError::migration_unfinished());
        }
        log_step(
            "interrupted promotion",
            "the live store is still the intact source; retrying the update",
        );
        discard(&candidate, "candidate");
        return remove_marker(live);
    }
    restored_and_checked(&recovery, live, || {
        validate_database(live, marker.source_version, false)
    })
    .map_err(|cause| StorageError::migration_not_put_back("startup rollback", cause))?;
    discard_superseded_points(live, &recovery);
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

/// Lists only regular files matching the exact managed recovery-point contract.
pub(super) fn managed_recovery_points(live: &Path) -> Result<Vec<PathBuf>, StorageError> {
    let entries = match fs::read_dir(parent_of(live)?.join(RECOVERY_DIRECTORY)) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries.map_err(|error| cleanup_failed("list", &error))?,
    };
    let mut points = entries
        .filter_map(|entry| {
            entry
                .inspect_err(|error| drop(cleanup_failed("list entry", error)))
                .ok()
        })
        .filter(|entry| {
            entry
                .file_type()
                .inspect_err(|error| drop(cleanup_failed("list entry", error)))
                .is_ok_and(|kind| kind.is_file())
        })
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

/// Removes every other recovery point of the same source schema as `kept`: earlier failed or
/// interrupted updates left them behind. Each is a full copy of the store, so an update that
/// fails on every start would pile them up, and rotation would let them push out an older
/// schema's last point (#319).
///
/// Call it only when `kept` has just been checked: it is then the newest good copy of that schema.
/// A failure is logged but never fatal.
fn discard_superseded_points(live: &Path, kept: &Path) {
    // A restore migrates its staging copy in the live store's folder (`restore_staging_path`), so
    // the other points there are the live store's own, not leftovers of this update.
    // shortcut: a check of the name, until restores migrate in a folder of their own (#321).
    let is_restore_staging = live
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with(RESTORE_STAGING_FILE_PREFIX));
    if is_restore_staging {
        return;
    }
    let schema_of = |point: &Path| recovery_metadata(point).map(|(_, _, version)| version);
    let Some(schema) = schema_of(kept) else {
        return;
    };
    for point in managed_recovery_points(live).unwrap_or_default() {
        if point != kept
            && schema_of(&point) == Some(schema)
            && let Err(error) = fs::remove_file(&point)
        {
            drop(cleanup_failed("remove", &error));
        }
    }
}

/// Retains the two newest completed managed recovery points and ignores lookalikes.
pub(super) fn prune_recovery_points(live: &Path) -> Result<(), StorageError> {
    let protected = if marker_exists(live)? {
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
