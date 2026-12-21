//! SQLite schema for the resumable native sqlite-vec semantic index.

/// Adds versioned semantic-index metadata, durable chunk mappings, and cosine vectors.
pub(super) const MIGRATION_18: &str = r#"
DROP TRIGGER IF EXISTS memory_embedding_records_after_delete;
DROP TRIGGER IF EXISTS memory_chunks_semantic_after_insert;
DROP TRIGGER IF EXISTS memory_chunks_semantic_after_delete;
DROP TABLE IF EXISTS memory_embedding_records;
DROP TABLE IF EXISTS memory_vector_index;
DROP TABLE IF EXISTS memory_semantic_metadata;

CREATE TABLE memory_semantic_metadata (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    embedding_version INTEGER NOT NULL CHECK (embedding_version > 0),
    model_code TEXT NOT NULL CHECK (length(trim(model_code)) > 0),
    model_variant TEXT NOT NULL CHECK (length(trim(model_variant)) > 0),
    runtime_version TEXT NOT NULL CHECK (length(trim(runtime_version)) > 0),
    dimensions INTEGER NOT NULL CHECK (dimensions > 0),
    chunking_version INTEGER NOT NULL CHECK (chunking_version > 0),
    index_generation INTEGER NOT NULL CHECK (index_generation > 0),
    input_contract TEXT NOT NULL CHECK (length(trim(input_contract)) > 0),
    state TEXT NOT NULL CHECK (state IN ('pending', 'loading_model', 'indexing', 'ready', 'failed')),
    completed_chunks INTEGER NOT NULL CHECK (completed_chunks >= 0),
    total_chunks INTEGER NOT NULL CHECK (total_chunks >= completed_chunks),
    error_code TEXT,
    updated_at_ms INTEGER NOT NULL
) STRICT;
INSERT INTO memory_semantic_metadata
    (singleton, embedding_version, model_code, model_variant, runtime_version, dimensions,
     chunking_version, index_generation, input_contract, state,
     completed_chunks, total_chunks, error_code, updated_at_ms)
SELECT 1, 1, 'onnx-community/embeddinggemma-300m-ONNX', 'EmbeddingGemma300MQ4',
       'fastembed-6', 768, 1, 1, 'embeddinggemma-document-v1',
       CASE WHEN COUNT(*) = 0 THEN 'ready' ELSE 'pending' END,
       0, COUNT(*), NULL, CAST(strftime('%s', 'now') AS INTEGER) * 1000
FROM memory_chunks;

CREATE TABLE memory_embedding_records (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    chunk_id TEXT NOT NULL UNIQUE REFERENCES memory_chunks(id) ON DELETE CASCADE,
    content_sha256 TEXT NOT NULL
        CHECK (length(content_sha256) = 64 AND content_sha256 NOT GLOB '*[^0-9a-f]*'),
    embedding_version INTEGER NOT NULL CHECK (embedding_version > 0),
    model_variant TEXT NOT NULL CHECK (length(trim(model_variant)) > 0),
    dimensions INTEGER NOT NULL CHECK (dimensions > 0),
    chunking_version INTEGER NOT NULL CHECK (chunking_version > 0),
    index_generation INTEGER NOT NULL CHECK (index_generation > 0),
    embedded_at_ms INTEGER NOT NULL
) STRICT;

CREATE VIRTUAL TABLE memory_vector_index USING vec0(
    embedding float[768] distance_metric=cosine
);

CREATE TRIGGER memory_embedding_records_after_delete
AFTER DELETE ON memory_embedding_records
BEGIN
    DELETE FROM memory_vector_index WHERE rowid = OLD.id;
END;

CREATE TRIGGER memory_chunks_semantic_after_insert
AFTER INSERT ON memory_chunks
BEGIN
    UPDATE memory_semantic_metadata
    SET state = 'pending',
        total_chunks = (SELECT COUNT(*) FROM memory_chunks),
        error_code = NULL,
        updated_at_ms = CAST(strftime('%s', 'now') AS INTEGER) * 1000
    WHERE singleton = 1;
END;

CREATE TRIGGER memory_chunks_semantic_after_delete
AFTER DELETE ON memory_chunks
BEGIN
    UPDATE memory_semantic_metadata
    SET completed_chunks = (SELECT COUNT(*) FROM memory_embedding_records),
        total_chunks = (SELECT COUNT(*) FROM memory_chunks),
        state = CASE
            WHEN (SELECT COUNT(*) FROM memory_embedding_records)
               = (SELECT COUNT(*) FROM memory_chunks) THEN 'ready'
            ELSE 'pending'
        END,
        error_code = NULL,
        updated_at_ms = CAST(strftime('%s', 'now') AS INTEGER) * 1000
    WHERE singleton = 1;
END;
"#;

/// Keeps the semantic progress counters by arithmetic instead of counting whole tables (#312).
///
/// Schema 18's insert trigger ran `SELECT COUNT(*)` over `memory_chunks`, and its delete trigger
/// counted `memory_chunks` and `memory_embedding_records` twice each, for every chunk. Forgetting
/// a long conversation or re-chunking a large file therefore read both indexes once or more per
/// chunk. Now:
/// - an inserted chunk adds one to `total_chunks`;
/// - a deleted embedding record takes one from `completed_chunks`. Deleting a chunk deletes its
///   record by `ON DELETE CASCADE`, and SQLite runs that cascade before the chunk's own AFTER
///   DELETE trigger, so the chunk trigger below already sees the lowered `completed_chunks`;
/// - a deleted chunk takes one from `total_chunks`, and the index is `ready` once every
///   remaining chunk has a record.
///
/// The `MAX` guards keep the table's CHECKs true if a counter ever drifts, so a drifted counter
/// can never make a user's delete fail. Drift does not last: every committed semantic batch and
/// every finished index pass recount both tables once (`update_progress_in_transaction`).
/// Inserting embedding records needs no trigger: the only inserter, `commit_semantic_batch`,
/// recounts in the same transaction. The upgrade recounts once.
pub(super) const MIGRATION_28: &str = r#"
DROP TRIGGER IF EXISTS memory_embedding_records_after_delete;
DROP TRIGGER IF EXISTS memory_chunks_semantic_after_insert;
DROP TRIGGER IF EXISTS memory_chunks_semantic_after_delete;

CREATE TRIGGER memory_embedding_records_after_delete
AFTER DELETE ON memory_embedding_records
BEGIN
    DELETE FROM memory_vector_index WHERE rowid = OLD.id;
    UPDATE memory_semantic_metadata
    SET completed_chunks = MAX(completed_chunks - 1, 0)
    WHERE singleton = 1;
END;

CREATE TRIGGER memory_chunks_semantic_after_insert
AFTER INSERT ON memory_chunks
BEGIN
    UPDATE memory_semantic_metadata
    SET state = 'pending',
        total_chunks = total_chunks + 1,
        error_code = NULL,
        updated_at_ms = CAST(strftime('%s', 'now') AS INTEGER) * 1000
    WHERE singleton = 1;
END;

-- In an UPDATE every right-hand side reads the row as it was before, so `total_chunks - 1` in
-- the CASE is the new total.
CREATE TRIGGER memory_chunks_semantic_after_delete
AFTER DELETE ON memory_chunks
BEGIN
    UPDATE memory_semantic_metadata
    SET total_chunks = MAX(total_chunks - 1, completed_chunks),
        state = CASE
            WHEN completed_chunks >= total_chunks - 1 THEN 'ready'
            ELSE 'pending'
        END,
        error_code = NULL,
        updated_at_ms = CAST(strftime('%s', 'now') AS INTEGER) * 1000
    WHERE singleton = 1;
END;

UPDATE memory_semantic_metadata
SET completed_chunks = (SELECT COUNT(*) FROM memory_embedding_records),
    total_chunks = (SELECT COUNT(*) FROM memory_chunks)
WHERE singleton = 1;
"#;
