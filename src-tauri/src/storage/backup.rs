//! Consistent manual backup and restore for Bottie's live SQLite store; rotation lives in `automatic_backup`.

use std::{
    fs,
    path::{Path, PathBuf},
};

use rusqlite::{
    Connection, MAIN_DB, OpenFlags,
    backup::{Backup, StepResult},
};

use super::database_files::{
    DATABASE_SIDECAR_SUFFIXES, move_database, remove_database_files, remove_database_sidecars,
    remove_dir_checked, remove_sidecar,
};
use super::error::{log_failed, log_step, sqlite_cause};
use super::fault_seam::{Fault, injected};
use super::migration_validation::{
    CheckFailed, read_only_connection, schema_version, table_exists,
};
use super::portable_backup::{
    PayloadFault, SkippedFiles, embed_portable_payload, missing_content_count, omitted_file_count,
    strip_portable_payload_from_connection, validate_portable_payload,
};
use super::recovery_marker::{clear_recovery_marker, write_recovery_marker};
use super::restore_staging::{
    RestoreStaging, install_attachment_staging, rollback_attachment_install, staged_copy_failed,
};
use super::staging_sweep::{StagingSweep, remove_stale_staging_files, stale_staging_cutoff};
use super::{CURRENT_SCHEMA_VERSION, ConversationStore, StorageError, now_ms};

/// The step every failure of a manual restore is logged under (#319).
pub(super) const RESTORE_STEP: &str = "restore";
const PRE_RESTORE_FILE_PREFIX: &str = "bottie-pre-restore";
/// Names an earlier backup's `-wal`, `-shm` and `-journal` files while a new backup takes its place
/// (`install_backup`). No sweep matches it.
const EARLIER_BACKUP_PREFIX: &str = ".bottie-earlier-backup";
pub(super) const MANUAL_BACKUP_STAGING_PREFIX: &str = ".bottie-backup";
pub(super) const REQUIRED_BACKUP_TABLES: &[&str] = &[
    "schema_migrations",
    "profiles",
    "conversations",
    "branches",
    "messages",
    "message_blocks",
];

/// Removes hour-old staging a killed manual backup left beside `destination`; call before
/// [`ConversationStore::backup_to`].
///
/// The user's folder has no startup sweep, so each backup clears it. Kept separate from the backup so its failures
/// are reported even when the backup itself then fails (#225); anything left is retried by the next backup there.
pub(crate) fn sweep_manual_backup_staging(destination: &Path) -> StagingSweep {
    remove_stale_staging_files(
        backup_directory(destination),
        MANUAL_BACKUP_STAGING_PREFIX,
        &[".part", ".part-journal", ".part-wal", ".part-shm"],
        stale_staging_cutoff(),
    )
}

/// The folder a backup to `destination` stages in; a bare filename stages in the working directory.
fn backup_directory(destination: &Path) -> &Path {
    destination
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

impl ConversationStore {
    /// Copies every committed page to an independently readable database through SQLite's online backup API.
    ///
    /// Returns how many attachment or image files were left out, split into missing and damaged.
    pub(crate) fn backup_to(&self, destination: &Path) -> Result<SkippedFiles, StorageError> {
        if paths_refer_to_same_file(&self.path, destination) {
            return Err(StorageError::invalid(
                "Choose a different location for the Bottie backup.",
            ));
        }
        // Build and verify beside the destination, then rename over it, so a failed backup
        // never destroys or replaces the user's previous backup.
        let staging = backup_directory(destination).join(format!(
            "{MANUAL_BACKUP_STAGING_PREFIX}-{}.part",
            uuid::Uuid::new_v4()
        ));
        let result = self.write_verified_backup(&staging).and_then(|skipped| {
            install_backup(&staging, destination)?;
            Ok(skipped)
        });
        remove_database_files(&staging);
        result
    }

    /// Writes a complete snapshot with its portable payload to `path` and verifies it.
    ///
    /// On failure `path` may hold partial bytes; callers write to a staging path and clean up.
    pub(super) fn write_verified_backup(&self, path: &Path) -> Result<SkippedFiles, StorageError> {
        let _ = remove_database_sidecars(path);
        let source = self.open()?;
        source
            .backup(MAIN_DB, path, None)
            .map_err(StorageError::backup_sqlite)?;
        let skipped =
            embed_portable_payload(path, &self.attachment_root(), &self.generated_asset_root())?;
        verify_backup(path)?;
        // Every row the snapshot lacks must be a file this backup actually skipped as missing or damaged.
        skipped.check_omitted(omitted_file_count(path).map_err(|fault| fault.backup_error())?)?;
        Ok(skipped)
    }

    /// Counts catalogued attachment and image files that are absent from the live store's disk.
    pub(crate) fn missing_content_files(&self) -> Result<usize, StorageError> {
        missing_content_count(
            &self.open()?,
            &self.attachment_root(),
            &self.generated_asset_root(),
        )
    }

    /// Chooses an application-private filename for the safety snapshot created before restore.
    pub(crate) fn pre_restore_backup_path(&self) -> Result<PathBuf, StorageError> {
        let parent = self
            .path
            .parent()
            .ok_or_else(StorageError::restore_safety_copy)?;
        Ok(parent.join(format!(
            "{PRE_RESTORE_FILE_PREFIX}-{}-{}.sqlite3",
            now_ms().map_err(|_| StorageError::restore_safety_copy())?,
            uuid::Uuid::new_v4()
        )))
    }

    /// Validates and restores one Bottie backup after preserving the current live store.
    ///
    /// Returns the files the safety copy left out, since rolling back to it would lose them (#269).
    /// A corrupt-store recovery preserves the damaged files as they are, so it leaves none out.
    pub(crate) fn restore_from(
        &self,
        source: &Path,
        safety_copy: &Path,
    ) -> Result<SkippedFiles, StorageError> {
        if self
            .recovery_required
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return self
                .recover_corrupt_store(source, safety_copy)
                .map(|()| SkippedFiles::default());
        }
        if paths_refer_to_same_file(&self.path, source) {
            return Err(StorageError::invalid_backup());
        }
        let logged = StorageError::during(RESTORE_STEP);
        validate_restore_source(source).map_err(&logged)?;
        let staging = RestoreStaging::create(&self.path).map_err(&logged)?;
        let restore_result = self
            .restore_through_staging(source, safety_copy, &staging)
            .map_err(&logged);
        staging.remove(RESTORE_STEP);
        self.settle_restore_pause(restore_result)
    }

    /// Migrates an isolated copy before changing the live store, then restores it through SQLite's backup API.
    fn restore_through_staging(
        &self,
        source: &Path,
        safety_copy: &Path,
        restore_staging: &RestoreStaging,
    ) -> Result<SkippedFiles, StorageError> {
        restore_staging.copy_and_update(source)?;
        let staging = &restore_staging.database();
        let attachment_staging = &restore_staging.attachments();
        let generated_asset_staging = &restore_staging.generated_assets();
        // The backup passed this check, so whatever its copy fails here, the copy is at fault.
        let checked = if injected(Fault::CheckStagedCopy) {
            Err(CheckFailed::mismatch("injected failure"))
        } else {
            check_restore_source(staging)
        };
        checked
            .map_err(|failed| staged_copy_failed(StorageError::invalid_backup().because(failed)))?;
        let has_portable_payload = restore_staging.unpack()?;
        let safety_copy_skipped = self.backup_to(safety_copy).map_err(|error| {
            StorageError::restore_safety_copy()
                .because(format!("safety copy: {}", error.log_text()))
        })?;
        // From here the live store changes. The marker, naming the safety copy, makes a process killed before
        // `settle_restore_pause` relaunch into recovery that offers this copy (#283). Without it, nothing starts.
        write_recovery_marker(&self.path, Some(safety_copy)).map_err(|error| {
            StorageError::restore_not_started(error.kind())
                .because(format!("recovery marker: {}", error.kind()))
        })?;
        // From here each cause is logged at once: undoing the step can fail for a cause of its own.
        let attachment_rollback = if has_portable_payload {
            Some(install_attachment_staging(
                attachment_staging,
                &self.attachment_root(),
                Fault::InstallAttachments,
            )?)
        } else {
            None
        };
        let generated_asset_rollback = if generated_asset_staging.exists() {
            match install_attachment_staging(
                generated_asset_staging,
                &self.generated_asset_root(),
                Fault::InstallGeneratedAssets,
            ) {
                Ok(rollback) => Some(rollback),
                Err(error) => {
                    self.roll_back_attachment_roots(attachment_rollback.as_deref(), None)?;
                    return Err(error);
                }
            }
        } else {
            None
        };
        let mut live = match self.open_for_restore() {
            Ok(live) => live,
            Err(error) => {
                log_step(RESTORE_STEP, format!("open: {}", error.log_text()));
                self.roll_back_attachment_roots(
                    attachment_rollback.as_deref(),
                    generated_asset_rollback.as_deref(),
                )?;
                return Err(StorageError::restore());
            }
        };
        let live_restored = if injected(Fault::LiveRestore) {
            Err("injected failure".to_owned())
        } else {
            live.restore(MAIN_DB, staging, None::<fn(_)>)
                .map_err(|error| sqlite_cause(&error))
        };
        if injected(Fault::KillAfterLiveRestore) {
            panic!("injected kill after the live restore");
        }
        if let Err(cause) = live_restored.and_then(|()| validate_live_restore(&live)) {
            log_step(RESTORE_STEP, format!("live store: {cause}"));
            let database_rolled_back = roll_back_live_database(&mut live, safety_copy);
            let roots_rolled_back = self.roll_back_attachment_roots(
                attachment_rollback.as_deref(),
                generated_asset_rollback.as_deref(),
            );
            // A failed rollback must not read as "your data was left as it was" (#272).
            return Err(database_rolled_back
                .and(roots_rolled_back)
                .err()
                .unwrap_or_else(StorageError::restore));
        }
        // The live store is final: a kill while the old folders are deleted must not relaunch into recovery.
        clear_recovery_marker(&self.path);
        for rollback in [attachment_rollback, generated_asset_rollback]
            .iter()
            .flatten()
        {
            // No sweep ever removes this folder, so the log is the only trace of a leftover.
            log_failed(
                RESTORE_STEP,
                "remove the previous files",
                remove_dir_checked(rollback),
            );
        }
        Ok(safety_copy_skipped)
    }

    /// Opens the live store so that each commit is on disk by the time the commit returns.
    ///
    /// Bottie's usual `synchronous = NORMAL` syncs a commit only at the next checkpoint. After a power loss the old
    /// database could then come back without its files, which the restore had already deleted (#327).
    pub(super) fn open_for_restore(&self) -> Result<Connection, StorageError> {
        let live = self.open()?;
        if injected(Fault::OpenForRestore) {
            return Err(StorageError::internal().because("injected failure"));
        }
        live.pragma_update(None, "synchronous", "FULL")?;
        // On macOS a plain fsync does not empty the drive's own cache. Other systems ignore this setting.
        live.pragma_update(None, "fullfsync", true)?;
        Ok(live)
    }

    /// Puts both previous file roots back, trying each, and fails if either stayed replaced.
    fn roll_back_attachment_roots(
        &self,
        attachment_rollback: Option<&Path>,
        generated_asset_rollback: Option<&Path>,
    ) -> Result<(), StorageError> {
        let generated = generated_asset_rollback.map_or(Ok(()), |rollback| {
            rollback_attachment_install(&self.generated_asset_root(), rollback)
        });
        let attachments = attachment_rollback.map_or(Ok(()), |rollback| {
            rollback_attachment_install(&self.attachment_root(), rollback)
        });
        generated.and(attachments)
    }
}

/// Renames a finished backup into place, over any earlier backup there.
///
/// SQLite would replay a WAL or journal left from the earlier file into the new backup, so one that stays fails the
/// backup (#323). They can also hold commits that are nowhere else in the earlier backup, so they are only moved aside
/// until the new backup is in place, and go back if it cannot take that place (#327).
fn install_backup(staging: &Path, destination: &Path) -> Result<(), StorageError> {
    // Not a staging name: the sweep must never delete a file that could not be put back.
    let aside = backup_directory(destination).join(format!(
        "{EARLIER_BACKUP_PREFIX}-{}.sqlite3",
        uuid::Uuid::new_v4()
    ));
    let installed = move_database(
        destination,
        &aside,
        &DATABASE_SIDECAR_SUFFIXES,
        Fault::MoveAside,
    )
    .map_err(|error| {
        format!(
            "moving an earlier -wal, -shm or -journal file away: {}",
            error.kind()
        )
    })
    .and_then(|()| fs::rename(staging, destination).map_err(|error| error.kind().to_string()));
    if let Err(failure) = installed {
        // The -shm is deleted, not put back: SQLite rebuilds it, so it must not keep the others from going back.
        let put_back = move_database(&aside, destination, &["-journal", "-wal"], Fault::PutBack);
        log_failed(
            "backup",
            "remove an earlier -shm file",
            remove_sidecar(&aside, "-shm"),
        );
        return Err(StorageError::backup_because(match put_back {
            Ok(()) => failure,
            Err(error) => format!(
                "{failure}; the earlier backup's -wal or -journal file could not be put back ({}) and is kept beside \
                 it as a {EARLIER_BACKUP_PREFIX} file",
                error.kind()
            ),
        }));
    }
    // The new backup is complete, and nothing reads these files under their new names.
    log_failed(
        "backup",
        "remove an earlier -wal, -shm or -journal file",
        remove_database_sidecars(&aside),
    );
    Ok(())
}

/// The creation time a safety copy's file name carries (`bottie-pre-restore-<ms>-<uuid>.sqlite3`), or `None` for any
/// other name, so a marker can only ever point recovery at a safety copy.
pub(super) fn safety_copy_timestamp_ms(file_name: &str) -> Option<i64> {
    let (timestamp, id) = file_name
        .strip_prefix(PRE_RESTORE_FILE_PREFIX)?
        .strip_prefix('-')?
        .strip_suffix(".sqlite3")?
        .split_once('-')?;
    uuid::Uuid::parse_str(id).ok()?;
    timestamp.parse().ok()
}

/// Returns whether two existing paths resolve to the same filesystem entry.
fn paths_refer_to_same_file(source: &Path, destination: &Path) -> bool {
    if source == destination {
        return true;
    }
    match (
        std::fs::canonicalize(source),
        std::fs::canonicalize(destination),
    ) {
        (Ok(source), Ok(destination)) => source == destination,
        _ => false,
    }
}

/// Reopens the completed snapshot and rejects output that fails SQLite's quick integrity check.
pub(super) fn verify_backup(path: &Path) -> Result<(), StorageError> {
    let connection = Connection::open(path).map_err(StorageError::backup_sqlite)?;
    let integrity: String = connection
        .pragma_query_value(None, "quick_check", |row| row.get(0))
        .map_err(StorageError::backup_sqlite)?;
    if integrity != "ok" {
        Err(StorageError::backup_because("the integrity check failed"))
    } else {
        validate_portable_payload(&connection)
            .map(|_| ())
            .map_err(|fault| fault.backup_error())
    }
}

/// Rejects corrupt, unrelated, empty, and newer-schema databases before live data can change.
///
/// A backup that could not be read is not called invalid: the user might discard a good one because its drive
/// dropped out or another program had it locked (#329).
pub(super) fn validate_restore_source(path: &Path) -> Result<(), StorageError> {
    check_restore_source(path).map_err(|failed| {
        if failed.could_not_read() {
            StorageError::restore_not_started(format!("the backup could not be read: {failed}"))
                .because(failed)
        } else {
            StorageError::invalid_backup().because(failed)
        }
    })
}

/// Names the first check that the database at `path` fails.
pub(super) fn check_restore_source(path: &Path) -> Result<(), CheckFailed> {
    let connection = read_only_connection(path)?;
    let integrity: String = connection
        .pragma_query_value(None, "quick_check", |row| row.get(0))
        .map_err(CheckFailed::sqlite("quick_check"))?;
    if integrity != "ok" {
        return Err(CheckFailed::mismatch("quick_check found damage"));
    }
    let version = schema_version(&connection)?;
    if !(1..=CURRENT_SCHEMA_VERSION).contains(&version) {
        return Err(CheckFailed::mismatch(format!(
            "schema version {version} is not one this build can restore"
        )));
    }
    for table in REQUIRED_BACKUP_TABLES {
        if !table_exists(&connection, table)? {
            return Err(CheckFailed::mismatch(format!("table {table} is missing")));
        }
    }
    let has_local_profile: bool = connection
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM profiles WHERE id = 'local')",
            [],
            |row| row.get(0),
        )
        .map_err(CheckFailed::sqlite("default profile"))?;
    if !has_local_profile {
        return Err(CheckFailed::mismatch("default profile is missing"));
    }
    validate_portable_payload(&connection)
        .map(drop)
        .map_err(|fault| match fault {
            PayloadFault::Sqlite(error) => CheckFailed::sqlite("payload")(error),
            found => CheckFailed::mismatch(format!("payload: {}", found.log_cause())),
        })
}

/// Copies a candidate into an isolated database while including any committed WAL content.
pub(super) fn copy_database(source: &Path, destination: &Path) -> Result<(), rusqlite::Error> {
    let connection = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    connection.backup(MAIN_DB, destination, None)
}

/// Confirms the restored destination still satisfies current Bottie integrity and schema policy,
/// and names the check that failed.
fn validate_live_restore(connection: &Connection) -> Result<(), String> {
    let integrity: String = connection
        .pragma_query_value(None, "quick_check", |row| row.get(0))
        .map_err(|error| format!("quick_check: {}", sqlite_cause(&error)))?;
    let version = schema_version(connection).map_err(|failed| failed.to_string())?;
    if integrity != "ok" {
        Err("quick_check found damage".to_owned())
    } else if version != CURRENT_SCHEMA_VERSION {
        Err(format!(
            "schema version {version}, expected {CURRENT_SCHEMA_VERSION}"
        ))
    } else {
        Ok(())
    }
}

/// Copies the pre-restore safety copy back over the live database after a failed restore.
///
/// The copy is opened read-only: `Connection::restore` would create a missing file and roll back to an empty
/// database. The copy carries the portable payload `backup_to` embeds, so it is stripped again afterwards.
/// Any failure returns `restore_rollback_failed`, since the live database may then hold part of the backup.
pub(super) fn roll_back_live_database(
    live: &mut Connection,
    safety_copy: &Path,
) -> Result<(), StorageError> {
    let failed = |cause: String| {
        StorageError::restore_rollback_failed().because(format!("rollback: {cause}"))
    };
    if injected(Fault::LiveRollback) {
        return Err(failed("injected failure".to_owned()));
    }
    let source = Connection::open_with_flags(safety_copy, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|error| failed(sqlite_cause(&error)))?;
    // One step of -1 copies every page; Busy or Locked counts as failure rather than a wait that could hang.
    match Backup::new(&source, live).and_then(|backup| backup.step(-1)) {
        Ok(StepResult::Done) => {}
        Ok(unfinished) => return Err(failed(format!("{unfinished:?}"))),
        Err(error) => return Err(failed(sqlite_cause(&error))),
    }
    strip_portable_payload_from_connection(live).map_err(|error| failed(error.log_text()))
}
