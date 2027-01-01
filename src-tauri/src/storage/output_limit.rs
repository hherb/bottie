//! The mark on a provider run whose reply was cut at the output-token limit (#351).

use rusqlite::{Transaction, params};

use super::{ConversationStore, StorageError, runs::active_response_message_id};

/// Schema 29: gives every provider run the mark, unset for the runs stored before it.
///
/// The column is added only when it is missing, and SQLite has no `ADD COLUMN IF NOT EXISTS`. The
/// newest migration must be safe to run again for the tests in `migration_rollback_tests.rs`, which
/// rewind only the version and its ledger row.
pub(super) fn add_output_limit_column(transaction: &Transaction<'_>) -> rusqlite::Result<()> {
    let present: bool = transaction.query_row(
        "SELECT EXISTS (SELECT 1 FROM pragma_table_info('provider_runs')
                        WHERE name = 'output_limit_reached')",
        [],
        |row| row.get(0),
    )?;
    if present {
        return Ok(());
    }
    transaction.execute_batch(
        "ALTER TABLE provider_runs ADD COLUMN output_limit_reached INTEGER NOT NULL DEFAULT 0
             CHECK (output_limit_reached IN (0, 1));",
    )
}

impl ConversationStore {
    /// Marks one active run's reply as cut at the output-token limit.
    pub(crate) fn mark_output_limit_reached(&self, run_id: &str) -> Result<(), StorageError> {
        let mut connection = self.open()?;
        let transaction =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        active_response_message_id(&transaction, run_id)?;
        transaction.execute(
            "UPDATE provider_runs SET output_limit_reached = 1 WHERE id = ?1",
            params![run_id],
        )?;
        transaction.commit()?;
        Ok(())
    }
}
