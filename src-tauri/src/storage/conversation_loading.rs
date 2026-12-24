//! Reads one whole conversation: the lineage of its selected branch, with runs, files and ratings.

use rusqlite::{Connection, OptionalExtension, params};

use super::{
    ConversationBranch, DEFAULT_PROFILE_ID, MessageState, ResponseRating, StorageError,
    StoredConversation, StoredMessage, StoredRole, attachments, conversation_attachments,
    generated_assets, message_content::load_blocks, runs,
};

/// Reconstructs one non-deleted conversation through an existing connection or transaction.
pub(super) fn load_conversation_from_connection(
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
