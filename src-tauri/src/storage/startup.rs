//! Opens the store: staged migration, then the checks and repairs every start needs.

use std::{
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
};

use rusqlite::Connection;

use super::{ConversationStore, StorageError, memory_semantic, migration_rollback};

impl ConversationStore {
    /// Creates the application directory, applies migrations, and verifies integrity.
    pub(crate) fn initialize(path: PathBuf) -> Result<Self, StorageError> {
        Self::initialize_with_migration_fault(path, migration_rollback::MigrationFault::None)
    }

    /// Initializes through the deterministic staged-migration fault boundary used by path-backed tests.
    pub(super) fn initialize_with_migration_fault(
        path: PathBuf,
        fault: migration_rollback::MigrationFault,
    ) -> Result<Self, StorageError> {
        let during = StorageError::during;
        memory_semantic::register_sqlite_vec().map_err(during("sqlite-vec"))?;
        migration_rollback::prepare_store(&path, fault)?;
        let store = Self {
            path,
            recovery_required: Arc::new(AtomicBool::new(false)),
            unsaved_semantic_failure: Arc::default(),
        };
        let mut connection = store.open().map_err(during("store open"))?;
        store.migrate(&mut connection)?;
        memory_semantic::validate_semantic_contract(&connection)
            .map_err(during("semantic contract"))?;
        if store
            .integrity_check(&connection)
            .map_err(during("integrity check"))?
            != "ok"
        {
            return Err(during("integrity check")(
                StorageError::internal().because("quick_check found damage"),
            ));
        }
        drop(connection);
        store
            .recover_interrupted_runs()
            .map_err(during("interrupted run recovery"))?;
        store
            .recover_interrupted_generated_images()
            .map_err(during("interrupted image recovery"))?;
        Ok(store)
    }

    /// Runs SQLite's bounded quick integrity check.
    pub(super) fn integrity_check(&self, connection: &Connection) -> Result<String, StorageError> {
        connection
            .pragma_query_value(None, "quick_check", |row| row.get(0))
            .map_err(Into::into)
    }
}
