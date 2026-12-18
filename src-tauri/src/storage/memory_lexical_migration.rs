//! SQLite migration for the native derived FTS5 lexical-memory index.

/// Adds the derived FTS5 index for final message text and ready extracted attachment text.
pub(super) const MIGRATION_16: &str = r#"
DROP TRIGGER IF EXISTS memory_message_blocks_after_insert;
DROP TRIGGER IF EXISTS memory_message_blocks_after_update;
DROP TRIGGER IF EXISTS memory_message_blocks_after_delete;
DROP TRIGGER IF EXISTS memory_messages_after_state_update;
DROP TRIGGER IF EXISTS memory_messages_after_delete;
DROP TRIGGER IF EXISTS memory_extractions_after_insert;
DROP TRIGGER IF EXISTS memory_extractions_after_update;
DROP TRIGGER IF EXISTS memory_extractions_after_delete;
DROP TABLE IF EXISTS memory_lexical_index;

CREATE VIRTUAL TABLE memory_lexical_index USING fts5(
    source_kind UNINDEXED,
    source_id UNINDEXED,
    profile_id UNINDEXED,
    created_at_ms UNINDEXED,
    text_content,
    tokenize = 'unicode61 remove_diacritics 2'
);

INSERT INTO memory_lexical_index
    (source_kind, source_id, profile_id, created_at_ms, text_content)
SELECT 'message', messages.id, conversations.profile_id, messages.created_at_ms,
       (
           SELECT group_concat(ordered_blocks.text_content, '')
           FROM (
               SELECT text_content FROM message_blocks
               WHERE message_id = messages.id AND block_type = 'text'
               ORDER BY ordinal
           ) AS ordered_blocks
       )
FROM messages
JOIN conversations ON conversations.id = messages.conversation_id
WHERE messages.state = 'final'
  AND EXISTS (
      SELECT 1 FROM message_blocks
      WHERE message_id = messages.id AND block_type = 'text' AND length(trim(text_content)) > 0
  );

INSERT INTO memory_lexical_index
    (source_kind, source_id, profile_id, created_at_ms, text_content)
SELECT 'attachment', attachments.id, 'local', attachments.created_at_ms,
       attachment_extractions.text_content
FROM attachments
JOIN attachment_extractions ON attachment_extractions.attachment_id = attachments.id
WHERE attachment_extractions.state = 'ready'
  AND length(trim(attachment_extractions.text_content)) > 0;

CREATE TRIGGER memory_message_blocks_after_insert
AFTER INSERT ON message_blocks
WHEN NEW.block_type = 'text'
BEGIN
    DELETE FROM memory_lexical_index
    WHERE source_kind = 'message' AND source_id = NEW.message_id;
    INSERT INTO memory_lexical_index
        (source_kind, source_id, profile_id, created_at_ms, text_content)
    SELECT 'message', messages.id, conversations.profile_id, messages.created_at_ms,
           (
               SELECT group_concat(ordered_blocks.text_content, '')
               FROM (
                   SELECT text_content FROM message_blocks
                   WHERE message_id = messages.id AND block_type = 'text'
                   ORDER BY ordinal
               ) AS ordered_blocks
           )
    FROM messages
    JOIN conversations ON conversations.id = messages.conversation_id
    WHERE messages.id = NEW.message_id AND messages.state = 'final'
      AND EXISTS (
          SELECT 1 FROM message_blocks
          WHERE message_id = messages.id AND block_type = 'text'
            AND length(trim(text_content)) > 0
      );
END;

CREATE TRIGGER memory_message_blocks_after_update
AFTER UPDATE OF message_id, ordinal, block_type, text_content ON message_blocks
BEGIN
    DELETE FROM memory_lexical_index
    WHERE source_kind = 'message' AND source_id IN (OLD.message_id, NEW.message_id);
    INSERT INTO memory_lexical_index
        (source_kind, source_id, profile_id, created_at_ms, text_content)
    SELECT 'message', messages.id, conversations.profile_id, messages.created_at_ms,
           (
               SELECT group_concat(ordered_blocks.text_content, '')
               FROM (
                   SELECT text_content FROM message_blocks
                   WHERE message_id = messages.id AND block_type = 'text'
                   ORDER BY ordinal
               ) AS ordered_blocks
           )
    FROM messages
    JOIN conversations ON conversations.id = messages.conversation_id
    WHERE messages.id IN (OLD.message_id, NEW.message_id) AND messages.state = 'final'
      AND EXISTS (
          SELECT 1 FROM message_blocks
          WHERE message_id = messages.id AND block_type = 'text'
            AND length(trim(text_content)) > 0
      );
END;

CREATE TRIGGER memory_message_blocks_after_delete
AFTER DELETE ON message_blocks
WHEN OLD.block_type = 'text'
BEGIN
    DELETE FROM memory_lexical_index
    WHERE source_kind = 'message' AND source_id = OLD.message_id;
    INSERT INTO memory_lexical_index
        (source_kind, source_id, profile_id, created_at_ms, text_content)
    SELECT 'message', messages.id, conversations.profile_id, messages.created_at_ms,
           (
               SELECT group_concat(ordered_blocks.text_content, '')
               FROM (
                   SELECT text_content FROM message_blocks
                   WHERE message_id = messages.id AND block_type = 'text'
                   ORDER BY ordinal
               ) AS ordered_blocks
           )
    FROM messages
    JOIN conversations ON conversations.id = messages.conversation_id
    WHERE messages.id = OLD.message_id AND messages.state = 'final'
      AND EXISTS (
          SELECT 1 FROM message_blocks
          WHERE message_id = messages.id AND block_type = 'text'
            AND length(trim(text_content)) > 0
      );
END;

CREATE TRIGGER memory_messages_after_state_update
AFTER UPDATE OF state ON messages
BEGIN
    DELETE FROM memory_lexical_index
    WHERE source_kind = 'message' AND source_id = NEW.id;
    INSERT INTO memory_lexical_index
        (source_kind, source_id, profile_id, created_at_ms, text_content)
    SELECT 'message', messages.id, conversations.profile_id, messages.created_at_ms,
           (
               SELECT group_concat(ordered_blocks.text_content, '')
               FROM (
                   SELECT text_content FROM message_blocks
                   WHERE message_id = messages.id AND block_type = 'text'
                   ORDER BY ordinal
               ) AS ordered_blocks
           )
    FROM messages
    JOIN conversations ON conversations.id = messages.conversation_id
    WHERE messages.id = NEW.id AND messages.state = 'final'
      AND EXISTS (
          SELECT 1 FROM message_blocks
          WHERE message_id = messages.id AND block_type = 'text'
            AND length(trim(text_content)) > 0
      );
END;

CREATE TRIGGER memory_messages_after_delete
AFTER DELETE ON messages
BEGIN
    DELETE FROM memory_lexical_index
    WHERE source_kind = 'message' AND source_id = OLD.id;
END;

CREATE TRIGGER memory_extractions_after_insert
AFTER INSERT ON attachment_extractions
BEGIN
    DELETE FROM memory_lexical_index
    WHERE source_kind = 'attachment' AND source_id = NEW.attachment_id;
    INSERT INTO memory_lexical_index
        (source_kind, source_id, profile_id, created_at_ms, text_content)
    SELECT 'attachment', attachments.id, 'local', attachments.created_at_ms,
           attachment_extractions.text_content
    FROM attachments
    JOIN attachment_extractions ON attachment_extractions.attachment_id = attachments.id
    WHERE attachments.id = NEW.attachment_id AND attachment_extractions.state = 'ready'
      AND length(trim(attachment_extractions.text_content)) > 0;
END;

CREATE TRIGGER memory_extractions_after_update
AFTER UPDATE OF attachment_id, state, text_content ON attachment_extractions
BEGIN
    DELETE FROM memory_lexical_index
    WHERE source_kind = 'attachment'
      AND source_id IN (OLD.attachment_id, NEW.attachment_id);
    INSERT INTO memory_lexical_index
        (source_kind, source_id, profile_id, created_at_ms, text_content)
    SELECT 'attachment', attachments.id, 'local', attachments.created_at_ms,
           attachment_extractions.text_content
    FROM attachments
    JOIN attachment_extractions ON attachment_extractions.attachment_id = attachments.id
    WHERE attachments.id IN (OLD.attachment_id, NEW.attachment_id)
      AND attachment_extractions.state = 'ready'
      AND length(trim(attachment_extractions.text_content)) > 0;
END;

CREATE TRIGGER memory_extractions_after_delete
AFTER DELETE ON attachment_extractions
BEGIN
    DELETE FROM memory_lexical_index
    WHERE source_kind = 'attachment' AND source_id = OLD.attachment_id;
END;
"#;

/// Lets the lexical triggers find a source's FTS row by rowid instead of scanning the index.
///
/// FTS5 can look a row up only by `rowid` (or by `MATCH`); its `source_kind` and `source_id`
/// columns are `UNINDEXED`, so schema 16's `DELETE ... WHERE source_id = ?` read every row, once
/// or twice per changed block, message or extraction (#308). `memory_lexical_rows` is an ordinary
/// indexed table that gives each source one stable FTS rowid. It is not tied to `messages.rowid`,
/// because `VACUUM` may renumber the rowids of a table with a TEXT primary key.
///
/// A source gets its mapping row the first time a trigger refreshes it, and loses it when the
/// message or extraction is deleted. The FTS table and the search query are unchanged. The
/// mapping is rebuilt from the rowids the index already has, so upgrading re-indexes nothing.
pub(super) const MIGRATION_27: &str = r#"
DROP TRIGGER IF EXISTS memory_message_blocks_after_insert;
DROP TRIGGER IF EXISTS memory_message_blocks_after_update;
DROP TRIGGER IF EXISTS memory_message_blocks_after_delete;
DROP TRIGGER IF EXISTS memory_messages_after_state_update;
DROP TRIGGER IF EXISTS memory_messages_after_delete;
DROP TRIGGER IF EXISTS memory_extractions_after_insert;
DROP TRIGGER IF EXISTS memory_extractions_after_update;
DROP TRIGGER IF EXISTS memory_extractions_after_delete;
DROP TABLE IF EXISTS memory_lexical_rows;

CREATE TABLE memory_lexical_rows (
    row_id INTEGER PRIMARY KEY,
    source_kind TEXT NOT NULL CHECK (source_kind IN ('message', 'attachment')),
    source_id TEXT NOT NULL,
    UNIQUE (source_kind, source_id)
) STRICT;

-- Keep each source's current FTS rowid. Schema 16's triggers deleted before they inserted, so
-- a source should have one row; any duplicate would be unreachable, so it is dropped.
INSERT INTO memory_lexical_rows (row_id, source_kind, source_id)
SELECT MIN(rowid), source_kind, source_id FROM memory_lexical_index
GROUP BY source_kind, source_id;
DELETE FROM memory_lexical_index
WHERE rowid NOT IN (SELECT row_id FROM memory_lexical_rows);

-- Each message trigger does three steps for the message it touches:
--   1. give the message a mapping row if it exists and has none;
--   2. delete its FTS row by rowid (a NULL rowid deletes nothing);
--   3. insert its text again under the same rowid if it is final and has visible text.
-- Step 1 reads `messages`, so a block deleted along with its message adds no mapping row.
CREATE TRIGGER memory_message_blocks_after_insert
AFTER INSERT ON message_blocks
WHEN NEW.block_type = 'text'
BEGIN
    INSERT INTO memory_lexical_rows (source_kind, source_id)
    SELECT 'message', messages.id FROM messages
    WHERE messages.id = NEW.message_id
      AND NOT EXISTS (
          SELECT 1 FROM memory_lexical_rows
          WHERE source_kind = 'message' AND source_id = messages.id
      );
    DELETE FROM memory_lexical_index WHERE rowid = (
        SELECT row_id FROM memory_lexical_rows
        WHERE source_kind = 'message' AND source_id = NEW.message_id
    );
    INSERT INTO memory_lexical_index
        (rowid, source_kind, source_id, profile_id, created_at_ms, text_content)
    SELECT memory_lexical_rows.row_id, 'message', messages.id, conversations.profile_id,
           messages.created_at_ms,
           (
               SELECT group_concat(ordered_blocks.text_content, '')
               FROM (
                   SELECT text_content FROM message_blocks
                   WHERE message_id = messages.id AND block_type = 'text'
                   ORDER BY ordinal
               ) AS ordered_blocks
           )
    FROM messages
    JOIN conversations ON conversations.id = messages.conversation_id
    JOIN memory_lexical_rows
      ON memory_lexical_rows.source_kind = 'message'
     AND memory_lexical_rows.source_id = messages.id
    WHERE messages.id = NEW.message_id AND messages.state = 'final'
      AND EXISTS (
          SELECT 1 FROM message_blocks
          WHERE message_id = messages.id AND block_type = 'text'
            AND length(trim(text_content)) > 0
      );
END;

CREATE TRIGGER memory_message_blocks_after_update
AFTER UPDATE OF message_id, ordinal, block_type, text_content ON message_blocks
BEGIN
    INSERT INTO memory_lexical_rows (source_kind, source_id)
    SELECT 'message', messages.id FROM messages
    WHERE messages.id IN (OLD.message_id, NEW.message_id)
      AND NOT EXISTS (
          SELECT 1 FROM memory_lexical_rows
          WHERE source_kind = 'message' AND source_id = messages.id
      );
    DELETE FROM memory_lexical_index WHERE rowid = (
        SELECT row_id FROM memory_lexical_rows
        WHERE source_kind = 'message' AND source_id = OLD.message_id
    );
    DELETE FROM memory_lexical_index WHERE rowid = (
        SELECT row_id FROM memory_lexical_rows
        WHERE source_kind = 'message' AND source_id = NEW.message_id
    );
    INSERT INTO memory_lexical_index
        (rowid, source_kind, source_id, profile_id, created_at_ms, text_content)
    SELECT memory_lexical_rows.row_id, 'message', messages.id, conversations.profile_id,
           messages.created_at_ms,
           (
               SELECT group_concat(ordered_blocks.text_content, '')
               FROM (
                   SELECT text_content FROM message_blocks
                   WHERE message_id = messages.id AND block_type = 'text'
                   ORDER BY ordinal
               ) AS ordered_blocks
           )
    FROM messages
    JOIN conversations ON conversations.id = messages.conversation_id
    JOIN memory_lexical_rows
      ON memory_lexical_rows.source_kind = 'message'
     AND memory_lexical_rows.source_id = messages.id
    WHERE messages.id IN (OLD.message_id, NEW.message_id) AND messages.state = 'final'
      AND EXISTS (
          SELECT 1 FROM message_blocks
          WHERE message_id = messages.id AND block_type = 'text'
            AND length(trim(text_content)) > 0
      );
END;

CREATE TRIGGER memory_message_blocks_after_delete
AFTER DELETE ON message_blocks
WHEN OLD.block_type = 'text'
BEGIN
    INSERT INTO memory_lexical_rows (source_kind, source_id)
    SELECT 'message', messages.id FROM messages
    WHERE messages.id = OLD.message_id
      AND NOT EXISTS (
          SELECT 1 FROM memory_lexical_rows
          WHERE source_kind = 'message' AND source_id = messages.id
      );
    DELETE FROM memory_lexical_index WHERE rowid = (
        SELECT row_id FROM memory_lexical_rows
        WHERE source_kind = 'message' AND source_id = OLD.message_id
    );
    INSERT INTO memory_lexical_index
        (rowid, source_kind, source_id, profile_id, created_at_ms, text_content)
    SELECT memory_lexical_rows.row_id, 'message', messages.id, conversations.profile_id,
           messages.created_at_ms,
           (
               SELECT group_concat(ordered_blocks.text_content, '')
               FROM (
                   SELECT text_content FROM message_blocks
                   WHERE message_id = messages.id AND block_type = 'text'
                   ORDER BY ordinal
               ) AS ordered_blocks
           )
    FROM messages
    JOIN conversations ON conversations.id = messages.conversation_id
    JOIN memory_lexical_rows
      ON memory_lexical_rows.source_kind = 'message'
     AND memory_lexical_rows.source_id = messages.id
    WHERE messages.id = OLD.message_id AND messages.state = 'final'
      AND EXISTS (
          SELECT 1 FROM message_blocks
          WHERE message_id = messages.id AND block_type = 'text'
            AND length(trim(text_content)) > 0
      );
END;

CREATE TRIGGER memory_messages_after_state_update
AFTER UPDATE OF state ON messages
BEGIN
    INSERT INTO memory_lexical_rows (source_kind, source_id)
    SELECT 'message', NEW.id
    WHERE NOT EXISTS (
        SELECT 1 FROM memory_lexical_rows
        WHERE source_kind = 'message' AND source_id = NEW.id
    );
    DELETE FROM memory_lexical_index WHERE rowid = (
        SELECT row_id FROM memory_lexical_rows
        WHERE source_kind = 'message' AND source_id = NEW.id
    );
    INSERT INTO memory_lexical_index
        (rowid, source_kind, source_id, profile_id, created_at_ms, text_content)
    SELECT memory_lexical_rows.row_id, 'message', messages.id, conversations.profile_id,
           messages.created_at_ms,
           (
               SELECT group_concat(ordered_blocks.text_content, '')
               FROM (
                   SELECT text_content FROM message_blocks
                   WHERE message_id = messages.id AND block_type = 'text'
                   ORDER BY ordinal
               ) AS ordered_blocks
           )
    FROM messages
    JOIN conversations ON conversations.id = messages.conversation_id
    JOIN memory_lexical_rows
      ON memory_lexical_rows.source_kind = 'message'
     AND memory_lexical_rows.source_id = messages.id
    WHERE messages.id = NEW.id AND messages.state = 'final'
      AND EXISTS (
          SELECT 1 FROM message_blocks
          WHERE message_id = messages.id AND block_type = 'text'
            AND length(trim(text_content)) > 0
      );
END;

CREATE TRIGGER memory_messages_after_delete
AFTER DELETE ON messages
BEGIN
    DELETE FROM memory_lexical_index WHERE rowid = (
        SELECT row_id FROM memory_lexical_rows
        WHERE source_kind = 'message' AND source_id = OLD.id
    );
    DELETE FROM memory_lexical_rows WHERE source_kind = 'message' AND source_id = OLD.id;
END;

-- The attachment triggers follow the same three steps, keyed by attachment id.
CREATE TRIGGER memory_extractions_after_insert
AFTER INSERT ON attachment_extractions
BEGIN
    INSERT INTO memory_lexical_rows (source_kind, source_id)
    SELECT 'attachment', attachments.id FROM attachments
    WHERE attachments.id = NEW.attachment_id
      AND NOT EXISTS (
          SELECT 1 FROM memory_lexical_rows
          WHERE source_kind = 'attachment' AND source_id = attachments.id
      );
    DELETE FROM memory_lexical_index WHERE rowid = (
        SELECT row_id FROM memory_lexical_rows
        WHERE source_kind = 'attachment' AND source_id = NEW.attachment_id
    );
    INSERT INTO memory_lexical_index
        (rowid, source_kind, source_id, profile_id, created_at_ms, text_content)
    SELECT memory_lexical_rows.row_id, 'attachment', attachments.id, 'local',
           attachments.created_at_ms, attachment_extractions.text_content
    FROM attachments
    JOIN attachment_extractions ON attachment_extractions.attachment_id = attachments.id
    JOIN memory_lexical_rows
      ON memory_lexical_rows.source_kind = 'attachment'
     AND memory_lexical_rows.source_id = attachments.id
    WHERE attachments.id = NEW.attachment_id AND attachment_extractions.state = 'ready'
      AND length(trim(attachment_extractions.text_content)) > 0;
END;

CREATE TRIGGER memory_extractions_after_update
AFTER UPDATE OF attachment_id, state, text_content ON attachment_extractions
BEGIN
    INSERT INTO memory_lexical_rows (source_kind, source_id)
    SELECT 'attachment', attachments.id FROM attachments
    WHERE attachments.id IN (OLD.attachment_id, NEW.attachment_id)
      AND NOT EXISTS (
          SELECT 1 FROM memory_lexical_rows
          WHERE source_kind = 'attachment' AND source_id = attachments.id
      );
    DELETE FROM memory_lexical_index WHERE rowid = (
        SELECT row_id FROM memory_lexical_rows
        WHERE source_kind = 'attachment' AND source_id = OLD.attachment_id
    );
    DELETE FROM memory_lexical_index WHERE rowid = (
        SELECT row_id FROM memory_lexical_rows
        WHERE source_kind = 'attachment' AND source_id = NEW.attachment_id
    );
    INSERT INTO memory_lexical_index
        (rowid, source_kind, source_id, profile_id, created_at_ms, text_content)
    SELECT memory_lexical_rows.row_id, 'attachment', attachments.id, 'local',
           attachments.created_at_ms, attachment_extractions.text_content
    FROM attachments
    JOIN attachment_extractions ON attachment_extractions.attachment_id = attachments.id
    JOIN memory_lexical_rows
      ON memory_lexical_rows.source_kind = 'attachment'
     AND memory_lexical_rows.source_id = attachments.id
    WHERE attachments.id IN (OLD.attachment_id, NEW.attachment_id)
      AND attachment_extractions.state = 'ready'
      AND length(trim(attachment_extractions.text_content)) > 0;
END;

CREATE TRIGGER memory_extractions_after_delete
AFTER DELETE ON attachment_extractions
BEGIN
    DELETE FROM memory_lexical_index WHERE rowid = (
        SELECT row_id FROM memory_lexical_rows
        WHERE source_kind = 'attachment' AND source_id = OLD.attachment_id
    );
    DELETE FROM memory_lexical_rows
    WHERE source_kind = 'attachment' AND source_id = OLD.attachment_id;
END;
"#;
