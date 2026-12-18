//! Rust-owned durable conversation storage.

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use rusqlite::{Connection, OptionalExtension, params};

mod attachment_delivery;
mod attachment_garbage_collection;
mod attachment_indexing;
mod attachment_policy;
mod attachment_preview;
mod attachment_processing;
pub(crate) mod attachments;
mod audio_attachments;
mod automatic_backup;
mod backup;
pub(crate) use backup::sweep_manual_backup_staging;
pub(crate) use portable_backup::SkippedFiles;
mod branching;
mod clock;
mod conversation_attachments;
mod docx;
mod error;
mod export;
pub(crate) mod extraction;
mod fault_seam;
#[cfg(test)]
mod forget_tests;
mod generated_asset_actions;
#[cfg(test)]
mod generated_asset_actions_tests;
#[cfg(test)]
mod generated_asset_lineage_tests;
#[cfg(test)]
mod generated_asset_recovery_tests;
mod generated_assets;
mod generated_assets_migration;
mod image_codec;
mod image_normalization;
mod lifecycle;
mod memory_chunks;
mod memory_chunks_migration;
mod memory_exclusion_migration;
mod memory_file_tool;
mod memory_filters;
mod memory_hybrid;
mod memory_lexical;
mod memory_lexical_migration;
mod memory_open;
mod memory_semantic;
mod memory_semantic_migration;
mod memory_semantic_query;
pub(crate) mod memory_tool;
mod message_content;
mod migrate;
mod migration_rollback;
mod migration_validation;
mod migrations;
mod portable_backup;
mod portable_export;
mod ratings;
mod recovery;
mod recovery_marker;
mod retention;
mod retention_migration;
mod runs;
mod search;
mod selection;
mod staging_sweep;
pub(crate) use staging_sweep::staging_cleanup_warning;
mod tool_approval_migration;
mod tool_approvals;
mod tool_audit_migration;
mod tools;
mod types;

pub(crate) use attachment_delivery::{ProviderAttachmentContext, ProviderImageFormat};
#[cfg(test)]
pub(crate) use attachment_delivery::{ProviderContextImage, ProviderContextMessage};
pub(crate) use attachment_garbage_collection::AttachmentGarbageCollection;
pub(crate) use attachment_indexing::{AttachmentIndexingState, StoredAttachmentIndexing};
pub(crate) use attachments::{IngestedAttachment, MAX_ATTACHMENT_SELECTION_COUNT};
use clock::now_ms;
pub(crate) use error::StorageError;
pub(crate) use extraction::StoredAttachmentExtraction;
pub(crate) use extraction::{AttachmentExtractionFormat, AttachmentExtractionState};
pub(crate) use generated_assets::{
    GeneratedAssetExecution, GeneratedAssetStatus, GeneratedImageProvenance,
    GeneratedImageRequestOptions, GeneratedImageRetry, GeneratedImageSourceFormat,
    GeneratedImageSourceType, PreparedGeneratedImage, StartedGeneratedImage, StoredGeneratedAsset,
    StoredGeneratedImageSource, ValidatedGeneratedImageSource, normalize_generated_png,
    validate_generated_image_source_references,
};
#[allow(unused_imports)]
pub(crate) use generated_assets::{GeneratedImageSourceReference, StartedGeneratedImageEdit};
pub(crate) use image_normalization::StoredImageNormalization;
pub(crate) use memory_file_tool::{
    MAX_SEARCH_ATTACHED_FILE_RESULTS, SEARCH_ATTACHED_FILES_TOOL_NAME, SearchAttachedFilesArguments,
};
pub(crate) use memory_filters::{
    MAX_MEMORY_CONVERSATION_ID_CHARACTERS, MAX_MEMORY_QUERY_CHARACTERS,
};
pub(crate) use memory_open::{
    MAX_OPEN_MEMORY_ID_CHARACTERS, MAX_OPEN_MEMORY_SURROUNDING_TURNS, OPEN_MEMORY_TOOL_NAME,
    OpenMemoryArguments,
};
pub(crate) use memory_semantic::DEFAULT_SEMANTIC_BATCH_SIZE;
pub(crate) use memory_semantic::{SemanticEmbedder, SemanticIndexProgress, SemanticIndexState};
pub(crate) use memory_tool::{
    MAX_SEARCH_MEMORY_RESULTS, SEARCH_MEMORY_TOOL_NAME, SearchMemoryArguments,
};
use message_content::{insert_blocks, load_blocks};
#[cfg(test)]
use migrations::{MIGRATION_1, MIGRATION_2, MIGRATION_3, MIGRATION_4};
pub(crate) use portable_export::ConversationFileExport;
pub(crate) use recovery::StorageRecoveryStatus;
pub(crate) use retention::{ConversationRetentionPeriod, ConversationRetentionPolicy};
pub(crate) use tool_approvals::{NewToolApproval, ToolApprovalDecision};
pub(crate) use tools::{NewToolInvocation, NewToolResult, ToolAuditOutcome, ToolAuditPolicy};
pub(crate) use types::{
    ConversationBranch, ConversationLifecycle, ConversationSearchResult, ConversationSummary,
    ForkedConversation, MessageState, NewProviderRun, NewStoredMessage, ProviderRunContext,
    ProviderRunState, ResponseRating, RunBlockKind, StoredAttachment, StoredConversation,
    StoredMessage, StoredProviderRun, StoredReasoningEffort, StoredRole, StoredUsage,
};

const CURRENT_SCHEMA_VERSION: i64 = 27;
const DEFAULT_PROFILE_ID: &str = "local";
const DEFAULT_PROFILE_NAME: &str = "Local profile";
const DEFAULT_BRANCH_NAME: &str = "Main";
const SQLITE_BUSY_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CONVERSATION_TITLE_CHARACTERS: usize = 80;

/// Path-backed SQLite store opened through short-lived configured connections.
#[derive(Clone, Debug)]
pub(crate) struct ConversationStore {
    path: PathBuf,
    recovery_required: Arc<AtomicBool>,
}

impl ConversationStore {
    /// Creates the application directory, applies migrations, and verifies integrity.
    pub(crate) fn initialize(path: PathBuf) -> Result<Self, StorageError> {
        Self::initialize_with_migration_fault(path, migration_rollback::MigrationFault::None)
    }

    /// Initializes through the deterministic staged-migration fault boundary used by path-backed tests.
    fn initialize_with_migration_fault(
        path: PathBuf,
        fault: migration_rollback::MigrationFault,
    ) -> Result<Self, StorageError> {
        memory_semantic::register_sqlite_vec()?;
        migration_rollback::prepare_store(&path, fault)?;
        let store = Self {
            path,
            recovery_required: Arc::new(AtomicBool::new(false)),
        };
        let mut connection = store.open()?;
        store.migrate(&mut connection)?;
        memory_semantic::validate_semantic_contract(&connection)?;
        if store.integrity_check(&connection)? != "ok" {
            return Err(StorageError::internal());
        }
        drop(connection);
        store.recover_interrupted_runs()?;
        store.recover_interrupted_generated_images()?;
        Ok(store)
    }

    /// Creates a conversation and its main branch in one immediate transaction.
    pub(crate) fn create_conversation(
        &self,
        title: &str,
    ) -> Result<StoredConversation, StorageError> {
        let title = normalized_title(title)?;
        let mut connection = self.open()?;
        let transaction =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let conversation_id = uuid::Uuid::new_v4().to_string();
        let branch_id = uuid::Uuid::new_v4().to_string();
        let now = now_ms()?;
        transaction.execute(
            "INSERT INTO conversations (id, profile_id, title, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?4)",
            params![conversation_id, DEFAULT_PROFILE_ID, title, now],
        )?;
        transaction.execute(
            "INSERT INTO branches (id, conversation_id, name, created_at_ms) VALUES (?1, ?2, ?3, ?4)",
            params![&branch_id, &conversation_id, DEFAULT_BRANCH_NAME, now],
        )?;
        transaction.execute(
            "UPDATE conversations SET current_branch_id = ?1 WHERE id = ?2",
            params![&branch_id, &conversation_id],
        )?;
        transaction.execute(
            "UPDATE profiles SET last_open_conversation_id = ?1 WHERE id = ?2",
            params![conversation_id, DEFAULT_PROFILE_ID],
        )?;
        transaction.commit()?;
        Ok(StoredConversation {
            id: conversation_id,
            title,
            current_branch_id: branch_id.clone(),
            branches: vec![ConversationBranch {
                id: branch_id,
                name: DEFAULT_BRANCH_NAME.into(),
            }],
            attachments: Vec::new(),
            messages: Vec::new(),
        })
    }

    /// Appends one message and its ordered retained attachment associations atomically.
    pub(crate) fn append_message_with_attachments(
        &self,
        message: NewStoredMessage,
        attachment_ids: &[String],
    ) -> Result<StoredMessage, StorageError> {
        let text = message.text.trim().to_owned();
        let reasoning = message
            .reasoning
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        if text.is_empty() && reasoning.is_none() {
            return Err(StorageError::invalid(
                "A stored message must contain text or reasoning.",
            ));
        }
        let mut connection = self.open()?;
        let transaction =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let branch_id: String = transaction
            .query_row(
                "SELECT conversations.current_branch_id FROM conversations
                 WHERE conversations.id = ?1 AND conversations.profile_id = ?2
                   AND conversations.deleted_at_ms IS NULL",
                params![message.conversation_id, DEFAULT_PROFILE_ID],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| StorageError::not_found("That conversation no longer exists."))?;
        if message.role == StoredRole::User {
            let has_active_run: bool = transaction.query_row(
                "SELECT EXISTS (
                     SELECT 1 FROM provider_runs WHERE conversation_id = ?1 AND state = 'running'
                     UNION ALL
                     SELECT 1 FROM generated_assets
                     JOIN messages ON messages.id = generated_assets.message_id
                     WHERE messages.conversation_id = ?1 AND generated_assets.status = 'pending'
                 )",
                [&message.conversation_id],
                |row| row.get(0),
            )?;
            if has_active_run {
                return Err(StorageError::invalid(
                    "Wait for the active response to finish before sending another message.",
                ));
            }
        }
        let parent_message_id: Option<String> = transaction
            .query_row(
                "SELECT id FROM messages WHERE branch_id = ?1 ORDER BY sequence DESC LIMIT 1",
                [&branch_id],
                |row| row.get(0),
            )
            .optional()?;
        let sequence: i64 = transaction.query_row(
            "SELECT COALESCE(MAX(sequence), -1) + 1 FROM messages WHERE branch_id = ?1",
            [&branch_id],
            |row| row.get(0),
        )?;
        let mut stored = StoredMessage {
            id: uuid::Uuid::new_v4().to_string(),
            role: message.role,
            text,
            reasoning,
            state: message.state,
            provider_id: message.provider_id,
            model_id: message.model_id,
            provider_run: None,
            rating: None,
            attachments: Vec::new(),
            generated_assets: Vec::new(),
            created_at_ms: now_ms()?,
        };
        transaction.execute(
            "INSERT INTO messages
             (id, conversation_id, branch_id, parent_message_id, role, state, provider_id, model_id,
              created_at_ms, sequence, provider_run_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, NULL)",
            params![
                stored.id,
                message.conversation_id,
                branch_id,
                parent_message_id,
                stored.role.as_str(),
                stored.state.as_str(),
                stored.provider_id,
                stored.model_id,
                stored.created_at_ms,
                sequence
            ],
        )?;
        insert_blocks(&transaction, &stored)?;
        memory_chunks::refresh_message_chunks(&transaction, &stored.id)?;
        stored.attachments = attachments::associate_message_attachments(
            &transaction,
            &stored.id,
            stored.role,
            attachment_ids,
        )?;
        transaction.execute(
            "UPDATE conversations SET updated_at_ms = ?1, archived_at_ms = NULL WHERE id = ?2",
            params![stored.created_at_ms, message.conversation_id],
        )?;
        transaction.commit()?;
        Ok(stored)
    }

    /// Reconstructs one non-deleted conversation and its current main branch.
    #[cfg(test)]
    pub(crate) fn load_conversation(
        &self,
        conversation_id: &str,
    ) -> Result<StoredConversation, StorageError> {
        let connection = self.open()?;
        load_conversation_from_connection(&connection, conversation_id)
    }

    /// Opens one connection with Bottie's durability and integrity policy enabled.
    fn open(&self) -> Result<Connection, StorageError> {
        if self.recovery_required.load(Ordering::Acquire) {
            return Err(StorageError::recovery_required());
        }
        Ok(self.open_unchecked()?)
    }

    /// Opens one configured connection while startup recovery is inspecting or replacing the store.
    fn open_unchecked(&self) -> rusqlite::Result<Connection> {
        let connection = Connection::open(&self.path)?;
        connection.busy_timeout(SQLITE_BUSY_TIMEOUT)?;
        connection.pragma_update(None, "foreign_keys", true)?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "synchronous", "NORMAL")?;
        Ok(connection)
    }

    /// Runs SQLite's bounded quick integrity check.
    fn integrity_check(&self, connection: &Connection) -> Result<String, StorageError> {
        connection
            .pragma_query_value(None, "quick_check", |row| row.get(0))
            .map_err(Into::into)
    }
}

/// Reconstructs one non-deleted conversation through an existing connection or transaction.
fn load_conversation_from_connection(
    connection: &Connection,
    conversation_id: &str,
) -> Result<StoredConversation, StorageError> {
    let (title, branch_id): (String, String) = connection
        .query_row(
            "SELECT title, current_branch_id FROM conversations
             WHERE id = ?1 AND profile_id = ?2 AND deleted_at_ms IS NULL",
            params![conversation_id, DEFAULT_PROFILE_ID],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or_else(|| StorageError::not_found("That conversation no longer exists."))?;
    let mut statement = connection.prepare(
        "WITH RECURSIVE lineage(id, parent_message_id, depth) AS (
             SELECT id, parent_message_id, 0 FROM messages
             WHERE id = (
                 SELECT id FROM messages WHERE branch_id = ?1 ORDER BY sequence DESC LIMIT 1
             )
             UNION ALL
             SELECT messages.id, messages.parent_message_id, lineage.depth + 1
             FROM messages JOIN lineage ON messages.id = lineage.parent_message_id
         )
         SELECT messages.id, messages.role, messages.state, messages.provider_id, messages.model_id,
                messages.provider_run_id, response_ratings.rating, messages.created_at_ms
         FROM lineage JOIN messages ON messages.id = lineage.id
         LEFT JOIN response_ratings ON response_ratings.message_id = messages.id
         ORDER BY lineage.depth DESC",
    )?;
    let rows = statement.query_map([&branch_id], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, Option<String>>(5)?,
            row.get::<_, Option<String>>(6)?,
            row.get::<_, i64>(7)?,
        ))
    })?;
    let mut messages = Vec::new();
    for row in rows {
        let (id, role, state, provider_id, model_id, provider_run_id, rating, created_at_ms) = row?;
        let (text, reasoning) = load_blocks(connection, &id)?;
        let provider_run = provider_run_id
            .as_deref()
            .map(|run_id| runs::load_provider_run(connection, run_id))
            .transpose()?;
        let attachments = attachments::load_message_attachments(connection, &id)?;
        let generated_assets = generated_assets::load_message_generated_assets(connection, &id)?;
        messages.push(StoredMessage {
            id,
            role: StoredRole::from_database(&role)?,
            text,
            reasoning,
            state: MessageState::from_database(&state)?,
            provider_id,
            model_id,
            provider_run,
            rating: rating
                .as_deref()
                .map(ResponseRating::from_database)
                .transpose()?,
            attachments,
            generated_assets,
            created_at_ms,
        });
    }
    let mut branch_statement = connection.prepare(
        "SELECT id, name FROM branches WHERE conversation_id = ?1 ORDER BY created_at_ms, id",
    )?;
    let branches = branch_statement
        .query_map([conversation_id], |row| {
            Ok(ConversationBranch {
                id: row.get(0)?,
                name: row.get(1)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let attachments =
        conversation_attachments::load_conversation_attachments(connection, conversation_id)?;
    Ok(StoredConversation {
        id: conversation_id.into(),
        title,
        current_branch_id: branch_id,
        branches,
        attachments,
        messages,
    })
}

/// Normalizes and bounds a conversation title without cutting inside a Unicode scalar value.
fn normalized_title(title: &str) -> Result<String, StorageError> {
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if title.is_empty() {
        return Err(StorageError::invalid(
            "A conversation title cannot be empty.",
        ));
    }
    Ok(title
        .chars()
        .take(MAX_CONVERSATION_TITLE_CHARACTERS)
        .collect())
}

#[cfg(test)]
mod attachment_delivery_tests;
#[cfg(test)]
mod attachment_garbage_collection_tests;
#[cfg(test)]
mod attachment_indexing_tests;
#[cfg(test)]
mod attachment_preview_tests;
#[cfg(test)]
mod attachment_processing_tests;
#[cfg(test)]
mod attachment_tests;
#[cfg(test)]
mod backup_missing_blob_tests;
#[cfg(test)]
mod backup_tests;
#[cfg(test)]
mod branch_tests;
#[cfg(test)]
mod export_tests;
#[cfg(test)]
mod extraction_tests;
#[cfg(test)]
mod generated_assets_tests;
#[cfg(test)]
mod image_normalization_tests;
#[cfg(test)]
mod memory_chunks_tests;
#[cfg(test)]
mod memory_exclusion_tests;
#[cfg(test)]
mod memory_file_tool_tests;
#[cfg(test)]
mod memory_hybrid_tests;
#[cfg(test)]
mod memory_lexical_tests;
#[cfg(test)]
mod memory_open_tests;
#[cfg(test)]
mod memory_semantic_query_tests;
#[cfg(test)]
mod memory_semantic_tests;
#[cfg(test)]
mod memory_tool_tests;
#[cfg(test)]
mod migration_rollback_tests;
#[cfg(test)]
mod performance_tests;
#[cfg(test)]
mod portable_export_tests;
#[cfg(test)]
mod rating_tests;
#[cfg(test)]
mod recovery_tests;
#[cfg(test)]
mod restore_fault_tests;
#[cfg(test)]
mod restore_marker_tests;
#[cfg(test)]
mod restore_rollback_tests;
#[cfg(test)]
mod retention_tests;
#[cfg(test)]
mod run_tests;
#[cfg(test)]
mod search_tests;
#[cfg(test)]
mod selection_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tool_tests;
