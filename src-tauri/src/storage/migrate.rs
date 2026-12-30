//! Transactional orchestration for ordered conversation-store migrations.

use rusqlite::{Connection, Transaction, params};

use super::{
    CURRENT_SCHEMA_VERSION, ConversationStore, DEFAULT_PROFILE_ID, DEFAULT_PROFILE_NAME,
    StorageError,
    error::sqlite_cause,
    generated_assets_migration::{MIGRATION_23, MIGRATION_24, MIGRATION_25},
    memory_chunks::{backfill_memory_chunks, rechunk_sources_whose_chunks_differ},
    memory_chunks_migration::MIGRATION_17,
    memory_exclusion_migration::MIGRATION_19,
    memory_lexical_migration::{MIGRATION_16, MIGRATION_27},
    memory_semantic_migration::{MIGRATION_18, MIGRATION_28},
    migrations::{
        MIGRATION_1, MIGRATION_2, MIGRATION_3, MIGRATION_4, MIGRATION_5, MIGRATION_6, MIGRATION_7,
        MIGRATION_8, MIGRATION_9, MIGRATION_10, MIGRATION_11, MIGRATION_12, MIGRATION_13,
        MIGRATION_14, MIGRATION_15, MIGRATION_26,
    },
    now_ms,
    output_limit::add_output_limit_column,
    retention_migration::MIGRATION_20,
    tool_approval_migration::MIGRATION_22,
    tool_audit_migration::MIGRATION_21,
};

/// Exact ordered migration ledger names for schema validation and application.
pub(super) const MIGRATION_NAMES: [&str; CURRENT_SCHEMA_VERSION as usize] = [
    "storage foundation",
    "branch-local message order",
    "provider runs and usage",
    "last open conversation",
    "selected conversation branch",
    "assistant response ratings",
    "tool invocations and results",
    "content-addressed attachments",
    "durable message attachments",
    "attachment text extraction",
    "bounded PDF text extraction",
    "bounded DOCX text extraction",
    "bounded image normalization",
    "attachment text indexing readiness",
    "conversation attachment scope",
    "FTS5 lexical memory foundation",
    "versioned deterministic memory chunks",
    "resumable sqlite-vec semantic index",
    "per-conversation memory exclusion",
    "time-based Trash retention",
    "structured tool execution audit",
    "append-only tool approval decisions",
    "assistant-owned generated image assets",
    "generated image request retry contract",
    "ordered generated image edit lineage",
    "memory chunk repair and foreign-key indexes",
    "rowid-keyed lexical index maintenance",
    "arithmetic semantic progress counters",
    "output-limit mark on provider runs",
];

/// Returns the exact ledger name for one supported schema version.
pub(super) fn migration_name(version: i64) -> Result<&'static str, StorageError> {
    usize::try_from(version - 1)
        .ok()
        .and_then(|index| MIGRATION_NAMES.get(index).copied())
        .ok_or_else(StorageError::migration)
}

impl ConversationStore {
    /// Applies each pending migration exactly once and ensures the built-in profile exists.
    pub(super) fn migrate(&self, connection: &mut Connection) -> Result<(), StorageError> {
        let version: i64 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(|error| {
                StorageError::migration_step("schema version read", sqlite_cause(&error))
            })?;
        if version > CURRENT_SCHEMA_VERSION {
            // The staged preflight refuses a newer store first, so this is a second guard.
            return Err(StorageError::migration_step(
                "schema version",
                format!("{version} is newer than this build's {CURRENT_SCHEMA_VERSION}"),
            ));
        }
        if version < 1 {
            apply_migration_with_backfill(connection, MIGRATION_1, 1, insert_default_profile)?;
        }
        if version < 2 {
            apply_migration(connection, MIGRATION_2, 2)?;
        }
        if version < 3 {
            apply_migration(connection, MIGRATION_3, 3)?;
        }
        if version < 4 {
            apply_migration(connection, MIGRATION_4, 4)?;
        }
        if version < 5 {
            apply_migration(connection, MIGRATION_5, 5)?;
        }
        if version < 6 {
            apply_migration(connection, MIGRATION_6, 6)?;
        }
        if version < 7 {
            apply_migration(connection, MIGRATION_7, 7)?;
        }
        if version < 8 {
            apply_migration(connection, MIGRATION_8, 8)?;
        }
        if version < 9 {
            apply_migration(connection, MIGRATION_9, 9)?;
        }
        if version < 10 {
            apply_migration(connection, MIGRATION_10, 10)?;
        }
        if version < 11 {
            apply_migration(connection, MIGRATION_11, 11)?;
        }
        if version < 12 {
            apply_migration(connection, MIGRATION_12, 12)?;
        }
        if version < 13 {
            apply_migration(connection, MIGRATION_13, 13)?;
        }
        if version < 14 {
            apply_migration(connection, MIGRATION_14, 14)?;
        }
        if version < 15 {
            apply_migration(connection, MIGRATION_15, 15)?;
        }
        if version < 16 {
            apply_migration(connection, MIGRATION_16, 16)?;
        }
        if version < 17 {
            apply_migration_with_backfill(connection, MIGRATION_17, 17, backfill_memory_chunks)?;
        }
        if version < 18 {
            apply_migration(connection, MIGRATION_18, 18)?;
        }
        if version < 19 {
            apply_migration(connection, MIGRATION_19, 19)?;
        }
        if version < 20 {
            apply_migration(connection, MIGRATION_20, 20)?;
        }
        if version < 21 {
            apply_migration(connection, MIGRATION_21, 21)?;
        }
        if version < 22 {
            apply_migration(connection, MIGRATION_22, 22)?;
        }
        if version < 23 {
            apply_migration(connection, MIGRATION_23, 23)?;
        }
        if version < 24 {
            apply_migration(connection, MIGRATION_24, 24)?;
        }
        if version < 25 {
            apply_migration(connection, MIGRATION_25, 25)?;
        }
        if version < 26 {
            apply_migration_with_backfill(
                connection,
                MIGRATION_26,
                26,
                rechunk_sources_whose_chunks_differ,
            )?;
        }
        if version < 27 {
            apply_migration(connection, MIGRATION_27, 27)?;
        }
        if version < 28 {
            apply_migration(connection, MIGRATION_28, 28)?;
        }
        if version < 29 {
            apply_migration_with_backfill(connection, "", 29, add_output_limit_column)?;
        }
        Ok(())
    }
}

/// Applies one migration's SQL plus a Rust data step, recorded in one immediate transaction,
/// so a crash leaves either none or all of it. Every failed step logs the version, the step and
/// a path-free cause (#310, #314), since the user only ever sees the generic `migration_failed`.
fn apply_migration_with_backfill(
    connection: &mut Connection,
    sql: &str,
    version: i64,
    backfill: fn(&Transaction<'_>) -> rusqlite::Result<()>,
) -> Result<(), StorageError> {
    let failed = |step: &'static str| {
        move |error: rusqlite::Error| {
            StorageError::migration_step(&format!("schema {version} {step}"), sqlite_cause(&error))
        }
    };
    let not_sqlite = |step: &'static str| {
        move |error: StorageError| {
            StorageError::migration_step(&format!("schema {version} {step}"), error.code)
        }
    };
    // These two fail only for a version this build does not know, or a clock set before 1970, so
    // the step name says it all and the cause is only the error code.
    let name = migration_name(version).map_err(not_sqlite("ledger name"))?;
    let applied_at_ms = now_ms().map_err(not_sqlite("clock"))?;
    let transaction = connection
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(failed("begin"))?;
    transaction.execute_batch(sql).map_err(failed("SQL"))?;
    backfill(&transaction).map_err(failed("data step"))?;
    transaction
        .execute(
            "INSERT INTO schema_migrations (version, name, applied_at_ms) VALUES (?1, ?2, ?3)",
            params![version, name, applied_at_ms],
        )
        .map_err(failed("ledger"))?;
    transaction
        .pragma_update(None, "user_version", version)
        .map_err(failed("version"))?;
    transaction.commit().map_err(failed("commit"))
}

/// Applies and records one migration that has no data step.
fn apply_migration(
    connection: &mut Connection,
    sql: &str,
    version: i64,
) -> Result<(), StorageError> {
    apply_migration_with_backfill(connection, sql, version, |_| Ok(()))
}

/// Schema 1's data step: creates the built-in profile every store needs. Its time is SQLite's
/// reading of the wall clock `now_ms` uses, rounded because `julianday` is a float.
fn insert_default_profile(transaction: &Transaction<'_>) -> rusqlite::Result<()> {
    transaction.execute(
        "INSERT INTO profiles (id, name, created_at_ms)
         VALUES (?1, ?2, CAST(round((julianday('now') - 2440587.5) * 86400000) AS INTEGER))",
        params![DEFAULT_PROFILE_ID, DEFAULT_PROFILE_NAME],
    )?;
    Ok(())
}
