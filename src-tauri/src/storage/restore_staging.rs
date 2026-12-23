//! The private folder in which a restore updates and unpacks its copy of the chosen backup.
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
    backup::copy_database,
    error::sqlite_cause,
    fault_seam::{Fault, injected},
    migration_rollback::MigrationFault,
};

pub(super) const RESTORE_STAGING_PREFIX: &str = ".bottie-restore-staging";

/// One restore's staging folder. It lies beside the live store, so its contents can be renamed into place.
///
/// Call `remove` when the restore ends. A folder that a killed restore leaves is swept by a later start
/// (`sweep_interrupted_restore_staging`).
pub(super) struct RestoreStaging {
    folder: PathBuf,
}

impl RestoreStaging {
    /// Creates an empty staging folder beside the live store.
    pub(super) fn create(live: &Path) -> Result<Self, StorageError> {
        let parent = live.parent().ok_or_else(StorageError::restore)?;
        let folder = parent.join(format!("{RESTORE_STAGING_PREFIX}-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&folder).map_err(|error| {
            StorageError::restore_not_started(error.kind()).because(error.kind())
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

    /// Copies the backup at `source` into this folder and updates the copy to the current schema.
    pub(super) fn copy_and_update(&self, source: &Path) -> Result<(), StorageError> {
        let staged = self.database();
        copy_database(source, &staged).map_err(|error| {
            StorageError::invalid_backup().because(format!("copy: {}", sqlite_cause(&error)))
        })?;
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
                StorageError::invalid_backup().because(format!("update: {}", error.log_text()))
            })
    }

    /// Removes the folder with everything the restore did not move out of it.
    pub(super) fn remove(self) {
        let _ = fs::remove_dir_all(self.folder);
    }
}
