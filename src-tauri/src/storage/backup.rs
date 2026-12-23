//! Consistent manual backup and restore for Bottie's live SQLite store; rotation lives in `automatic_backup`.

use std::{
    fs,
    path::{Path, PathBuf},
};

use rusqlite::{
    Connection, MAIN_DB, OpenFlags,
    backup::{Backup, StepResult},
};

use super::fault_seam::{Fault, injected};
use super::portable_backup::{
    SkippedFiles, embed_portable_payload, extract_portable_payload, missing_content_count,
    omitted_file_count, strip_portable_payload, strip_portable_payload_from_connection,
    validate_portable_payload,
};
use super::recovery_marker::{clear_recovery_marker, write_recovery_marker};
use super::staging_sweep::{StagingSweep, remove_stale_staging_files, stale_staging_cutoff};
use super::{CURRENT_SCHEMA_VERSION, ConversationStore, StorageError, now_ms};

const PRE_RESTORE_FILE_PREFIX: &str = "bottie-pre-restore";
pub(super) const RESTORE_STAGING_FILE_PREFIX: &str = ".bottie-restore-staging";
pub(super) const ATTACHMENT_RESTORE_STAGING_PREFIX: &str = ".bottie-attachment-restore";
pub(super) const GENERATED_ASSET_RESTORE_STAGING_PREFIX: &str = ".bottie-generated-asset-restore";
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
            let _ = remove_database_sidecars(destination);
            fs::rename(&staging, destination)
                .map_err(|error| StorageError::backup_because(error.kind()))?;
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
        validate_restore_source(source)?;
        let staging = restore_staging_path(&self.path)?;
        let attachment_staging = attachment_restore_staging_path(&self.path)?;
        let generated_asset_staging = generated_asset_restore_staging_path(&self.path)?;
        let restore_result = self.restore_through_staging(
            source,
            safety_copy,
            &staging,
            &attachment_staging,
            &generated_asset_staging,
        );
        remove_database_files(&staging);
        let _ = fs::remove_dir_all(&attachment_staging);
        let _ = fs::remove_dir_all(&generated_asset_staging);
        self.settle_restore_pause(restore_result)
    }

    /// Migrates an isolated copy before changing the live store, then restores it through SQLite's backup API.
    fn restore_through_staging(
        &self,
        source: &Path,
        safety_copy: &Path,
        staging: &Path,
        attachment_staging: &Path,
        generated_asset_staging: &Path,
    ) -> Result<SkippedFiles, StorageError> {
        copy_database(source, staging).map_err(|_| StorageError::invalid_backup())?;
        ConversationStore::initialize(staging.to_path_buf())
            .map_err(|_| StorageError::invalid_backup())?;
        validate_restore_source(staging)?;
        let has_portable_payload =
            extract_portable_payload(staging, attachment_staging, generated_asset_staging)?;
        strip_portable_payload(staging)?;
        let safety_copy_skipped = self
            .backup_to(safety_copy)
            .map_err(|_| StorageError::restore_safety_copy())?;
        // From here the live store changes. The marker, naming the safety copy, makes a process killed before
        // `settle_restore_pause` relaunch into recovery that offers this copy (#283). Without it, nothing starts.
        write_recovery_marker(&self.path, Some(safety_copy))
            .map_err(|error| StorageError::restore_not_started(error.kind()))?;
        let attachment_rollback = if has_portable_payload {
            Some(install_attachment_staging(
                attachment_staging,
                &self.attachment_root(),
            )?)
        } else {
            None
        };
        let generated_asset_rollback = if generated_asset_staging.exists() {
            match install_attachment_staging(generated_asset_staging, &self.generated_asset_root())
            {
                Ok(rollback) => Some(rollback),
                Err(error) => {
                    self.roll_back_attachment_roots(attachment_rollback.as_deref(), None)?;
                    return Err(error);
                }
            }
        } else {
            None
        };
        let mut live = match self.open() {
            Ok(live) => live,
            Err(_) => {
                self.roll_back_attachment_roots(
                    attachment_rollback.as_deref(),
                    generated_asset_rollback.as_deref(),
                )?;
                return Err(StorageError::restore());
            }
        };
        let live_restored =
            !injected(Fault::LiveRestore) && live.restore(MAIN_DB, staging, None::<fn(_)>).is_ok();
        if injected(Fault::KillAfterLiveRestore) {
            panic!("injected kill after the live restore");
        }
        if !live_restored || validate_live_restore(&live).is_err() {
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
        if let Some(rollback) = attachment_rollback {
            let _ = fs::remove_dir_all(rollback);
        }
        if let Some(rollback) = generated_asset_rollback {
            let _ = fs::remove_dir_all(rollback);
        }
        Ok(safety_copy_skipped)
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
pub(super) fn validate_restore_source(path: &Path) -> Result<(), StorageError> {
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|_| StorageError::invalid_backup())?;
    let integrity: String = connection
        .pragma_query_value(None, "quick_check", |row| row.get(0))
        .map_err(|_| StorageError::invalid_backup())?;
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|_| StorageError::invalid_backup())?;
    if integrity != "ok" || !(1..=CURRENT_SCHEMA_VERSION).contains(&version) {
        return Err(StorageError::invalid_backup());
    }
    for table in REQUIRED_BACKUP_TABLES {
        let exists: bool = connection
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1)",
                [table],
                |row| row.get(0),
            )
            .map_err(|_| StorageError::invalid_backup())?;
        if !exists {
            return Err(StorageError::invalid_backup());
        }
    }
    let has_local_profile: bool = connection
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM profiles WHERE id = 'local')",
            [],
            |row| row.get(0),
        )
        .map_err(|_| StorageError::invalid_backup())?;
    if has_local_profile {
        validate_portable_payload(&connection)?;
        Ok(())
    } else {
        Err(StorageError::invalid_backup())
    }
}

/// Chooses a unique same-parent directory for rehydrating a portable attachment payload.
fn attachment_restore_staging_path(live: &Path) -> Result<PathBuf, StorageError> {
    let parent = live.parent().ok_or_else(StorageError::restore)?;
    Ok(parent.join(format!(
        "{ATTACHMENT_RESTORE_STAGING_PREFIX}-{}",
        uuid::Uuid::new_v4()
    )))
}

/// Chooses a unique same-parent directory for rehydrating generated PNG payloads.
fn generated_asset_restore_staging_path(live: &Path) -> Result<PathBuf, StorageError> {
    let parent = live.parent().ok_or_else(StorageError::restore)?;
    Ok(parent.join(format!(
        "{GENERATED_ASSET_RESTORE_STAGING_PREFIX}-{}",
        uuid::Uuid::new_v4()
    )))
}

/// Installs staged attachment bytes while retaining the previous root for rollback.
fn install_attachment_staging(staging: &Path, live: &Path) -> Result<PathBuf, StorageError> {
    let parent = live.parent().ok_or_else(StorageError::restore)?;
    let rollback = parent.join(format!(
        ".bottie-attachment-rollback-{}",
        uuid::Uuid::new_v4()
    ));
    if live.exists() && fs::rename(live, &rollback).is_err() {
        let _ = fs::remove_dir_all(staging);
        return Err(StorageError::restore());
    }
    if fs::rename(staging, live).is_err() {
        let put_back = !rollback.exists() || fs::rename(&rollback, live).is_ok();
        let _ = fs::remove_dir_all(staging);
        return Err(if put_back {
            StorageError::restore()
        } else {
            StorageError::restore_rollback_failed()
        });
    }
    Ok(rollback)
}

/// Restores the previous attachment root after a database-installation failure.
///
/// Fails with `restore_rollback_failed` when the previous root stays in its hidden rollback folder,
/// for example because a file the backup installed could not be removed. With no previous root,
/// leftover backup files are only unreferenced, so that counts as rolled back.
pub(super) fn rollback_attachment_install(
    live: &Path,
    rollback: &Path,
) -> Result<(), StorageError> {
    let _ = fs::remove_dir_all(live);
    if rollback.exists() && fs::rename(rollback, live).is_err() {
        return Err(StorageError::restore_rollback_failed());
    }
    Ok(())
}

/// Copies a candidate into an isolated database while including any committed WAL content.
pub(super) fn copy_database(source: &Path, destination: &Path) -> Result<(), rusqlite::Error> {
    let connection = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    connection.backup(MAIN_DB, destination, None)
}

/// Confirms the restored destination still satisfies current Bottie integrity and schema policy.
fn validate_live_restore(connection: &Connection) -> Result<(), StorageError> {
    let integrity: String = connection
        .pragma_query_value(None, "quick_check", |row| row.get(0))
        .map_err(|_| StorageError::restore())?;
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|_| StorageError::restore())?;
    if integrity == "ok" && version == CURRENT_SCHEMA_VERSION {
        Ok(())
    } else {
        Err(StorageError::restore())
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
    if injected(Fault::LiveRollback) {
        return Err(StorageError::restore_rollback_failed());
    }
    let source = Connection::open_with_flags(safety_copy, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|_| StorageError::restore_rollback_failed())?;
    // One step of -1 copies every page; Busy or Locked counts as failure rather than a wait that could hang.
    let copied = Backup::new(&source, live).and_then(|backup| backup.step(-1));
    if !matches!(copied, Ok(StepResult::Done)) {
        return Err(StorageError::restore_rollback_failed());
    }
    strip_portable_payload_from_connection(live)
        .map_err(|_| StorageError::restore_rollback_failed())
}

/// Chooses a unique same-directory staging file so restore never mutates the selected backup.
pub(super) fn restore_staging_path(live: &Path) -> Result<PathBuf, StorageError> {
    let parent = live.parent().ok_or_else(StorageError::restore)?;
    Ok(parent.join(format!(
        "{RESTORE_STAGING_FILE_PREFIX}-{}.sqlite3",
        uuid::Uuid::new_v4()
    )))
}

/// Removes the exact temporary database and any SQLite sidecars left by validation.
pub(super) fn remove_database_files(path: &Path) {
    let _ = remove_database_files_checked(path);
}

/// Removes a database and its SQLite sidecars. It tries every file and returns the first failure (#319).
///
/// A file that was already absent counts as removed. Use this where a leftover matters, e.g. a WAL that SQLite
/// would replay into the next database opened at `path` (#279).
pub(super) fn remove_database_files_checked(path: &Path) -> std::io::Result<()> {
    let main_removed = remove_file_checked(path);
    let sidecars_removed = remove_database_sidecars(path);
    main_removed.and(sidecars_removed)
}

/// Removes only SQLite WAL/shared-memory sidecars for one exact database path. It tries both and returns the first
/// failure.
fn remove_database_sidecars(path: &Path) -> std::io::Result<()> {
    let mut all_removed = Ok(());
    for suffix in ["-wal", "-shm"] {
        let mut sidecar = path.as_os_str().to_os_string();
        sidecar.push(suffix);
        all_removed = all_removed.and(remove_file_checked(&PathBuf::from(sidecar)));
    }
    all_removed
}

/// Removes one file; a file that was already absent counts as removed.
fn remove_file_checked(path: &Path) -> std::io::Result<()> {
    let removed = match fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    };
    if injected(Fault::RemoveChecked) {
        return Err(std::io::Error::other("injected removal failure"));
    }
    removed
}

/// Removes a folder tree, returning whether it is gone; a folder that was already absent counts as removed.
pub(super) fn remove_dir_checked(path: &Path) -> bool {
    let removed = match fs::remove_dir_all(path) {
        Ok(()) => true,
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    };
    removed && !injected(Fault::RemoveChecked)
}
