//! The private folder in which a restore updates and unpacks its copy of the chosen backup, and the installation of
//! the unpacked files.
//!
//! A schema update keeps its marker, lock and recovery points in the folder of the store it updates. In the live
//! store's folder, the next start would take them for the live store's own: after a kill at the wrong moment it put
//! the backup over a damaged store that recovery had promised to keep (#321).

use std::{
    fs,
    path::{Path, PathBuf},
};

use super::{
    ConversationStore, StorageError,
    backup::{RESTORE_STEP, copy_database},
    database_files::remove_dir_checked,
    error::{log_failed, sqlite_cause},
    fault_seam::{Fault, injected, unless_injected},
    migration_rollback::MigrationFault,
    portable_backup::{extract_portable_payload, strip_portable_payload},
};

pub(super) const RESTORE_STAGING_PREFIX: &str = ".bottie-restore-staging";

/// One restore's staging folder. It lies beside the live store, so its contents can be renamed into place.
///
/// Call `remove` when the restore ends. A folder that a killed restore leaves is swept by a later start that is not
/// paused for recovery (`sweep_interrupted_restore_staging`).
pub(super) struct RestoreStaging {
    folder: PathBuf,
}

impl RestoreStaging {
    /// Creates an empty staging folder beside the live store.
    pub(super) fn create(live: &Path) -> Result<Self, StorageError> {
        let parent = live
            .parent()
            .ok_or_else(|| no_parent_folder("staging folder"))?;
        let folder = parent.join(format!("{RESTORE_STAGING_PREFIX}-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&folder).map_err(|error| {
            StorageError::restore_not_started(error.kind())
                .because(format!("staging folder: {}", error.kind()))
        })?;
        Ok(Self { folder })
    }

    /// The copy of the chosen backup, so that a restore never changes the backup itself.
    pub(super) fn database(&self) -> PathBuf {
        self.folder.join("store.sqlite3")
    }

    /// The single-file database that guided recovery renames into the live path.
    pub(super) fn replacement(&self) -> PathBuf {
        self.folder.join("replacement.sqlite3")
    }

    /// The attachment files unpacked from the backup.
    pub(super) fn attachments(&self) -> PathBuf {
        self.folder.join("unpacked-attachments")
    }

    /// The generated images unpacked from the backup.
    pub(super) fn generated_assets(&self) -> PathBuf {
        self.folder.join("unpacked-generated-assets")
    }

    /// Copies the backup at `source`, which must have passed `validate_restore_source`, into this folder and updates
    /// the copy to the current schema.
    ///
    /// The backup passed its checks, so a failure here must not tell the user that it is not a valid one: they might
    /// discard a good backup because the disk was full (#325).
    pub(super) fn copy_and_update(&self, source: &Path) -> Result<(), StorageError> {
        let staged = self.database();
        let not_copied = |cause: String| {
            StorageError::restore_not_started(&cause).because(format!("copy: {cause}"))
        };
        if injected(Fault::CopyBackup) {
            return Err(not_copied("injected failure".to_owned()));
        }
        copy_database(source, &staged).map_err(|error| not_copied(sqlite_cause(&error)))?;
        if injected(Fault::KillStagingMigration) {
            let _ = ConversationStore::initialize_with_migration_fault(
                staged,
                MigrationFault::AfterPromotionMarker,
            );
            panic!("injected kill while the staged backup was being updated");
        }
        ConversationStore::initialize(staged)
            .map(drop)
            .map_err(|error| {
                // The migration logs its cause but returns only a generic failure, so the message names both.
                StorageError::restore_not_started(
                    "its copy of the backup could not be updated: the disk may be full, or the backup damaged",
                )
                .because(format!("update: {}", error.log_text()))
            })
    }

    /// Unpacks the files the updated copy carries, then drops the tables that held them. Returns whether it had any.
    pub(super) fn unpack(&self) -> Result<bool, StorageError> {
        extract_portable_payload(
            &self.database(),
            &self.attachments(),
            &self.generated_assets(),
        )
        .and_then(|has_payload| strip_portable_payload(&self.database()).map(|()| has_payload))
        .map_err(staged_copy_failed)
    }

    /// Removes the folder with everything the restore did not move out of it. A leftover is a full copy of the
    /// backup, so it is logged under `step`; it never fails the restore.
    pub(super) fn remove(self, step: &str) {
        log_failed(
            step,
            "remove the staging folder",
            remove_dir_checked(&self.folder),
        );
    }
}

/// A path without a folder to work in, which no path Bottie builds is. `step` names the failed step in the log.
pub(super) fn no_parent_folder(step: &str) -> StorageError {
    StorageError::restore_not_started("no parent folder")
        .because(format!("{step}: no parent folder"))
}

/// Rewords "Choose a valid Bottie backup." when Bottie's own staged copy failed a check that the backup itself had
/// passed: the fault is then on Bottie's disk (#325). Other errors pass through.
pub(super) fn staged_copy_failed(error: StorageError) -> StorageError {
    if error != StorageError::invalid_backup() {
        return error;
    }
    StorageError::restore_not_started("its copy of the backup could not be read back")
        .because(format!("staged copy: {}", error.log_text()))
}

/// Installs staged attachment bytes while retaining the previous root for rollback. Logs its failures; `fault` lets a
/// test cause one.
pub(super) fn install_attachment_staging(
    staging: &Path,
    live: &Path,
    fault: Fault,
) -> Result<PathBuf, StorageError> {
    let parent = live.parent().ok_or_else(StorageError::restore)?;
    let rollback = parent.join(format!(
        ".bottie-attachment-rollback-{}",
        uuid::Uuid::new_v4()
    ));
    if live.exists()
        && log_failed(
            RESTORE_STEP,
            "move files aside",
            fs::rename(live, &rollback),
        )
    {
        return Err(StorageError::restore());
    }
    let installed = unless_injected(fault, || fs::rename(staging, live));
    if log_failed(RESTORE_STEP, "install files", installed) {
        rollback_attachment_install(live, &rollback)?;
        return Err(StorageError::restore());
    }
    Ok(rollback)
}

/// Restores the previous attachment root after a database-installation failure.
///
/// Logs its failures, and fails with `restore_rollback_failed` when the previous root stays in its hidden rollback
/// folder, for example because a file the backup installed could not be removed. With no previous root, leftover
/// backup files are only unreferenced, so that counts as rolled back.
pub(super) fn rollback_attachment_install(
    live: &Path,
    rollback: &Path,
) -> Result<(), StorageError> {
    log_failed(
        RESTORE_STEP,
        "remove the failed install",
        remove_dir_checked(live),
    );
    let put_back = || unless_injected(Fault::PutBack, || fs::rename(rollback, live));
    if rollback.exists() && log_failed(RESTORE_STEP, "put files back", put_back()) {
        return Err(StorageError::restore_rollback_failed());
    }
    Ok(())
}
