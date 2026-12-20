//! Schema 28 progress-counter tests: the semantic triggers keep `completed_chunks` and
//! `total_chunks` equal to the real row counts by arithmetic, without counting whole tables for
//! every changed chunk (#312).

use super::{
    super::{ConversationStore, tests::test_database_path},
    EMBEDDING_DIMENSIONS, FixtureEmbedder, SemanticIndexState, append_chunked_message,
};

/// Reads the stored counters and state next to the real counts they must match.
fn counters(connection: &rusqlite::Connection) -> ((i64, i64, String), (i64, i64)) {
    let stored = connection
        .query_row(
            "SELECT completed_chunks, total_chunks, state FROM memory_semantic_metadata",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .expect("semantic counters should load");
    let real = connection
        .query_row(
            "SELECT (SELECT COUNT(*) FROM memory_embedding_records),
                    (SELECT COUNT(*) FROM memory_chunks)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("real rows should count");
    (stored, real)
}

/// Moves one conversation to Trash and forgets it, which deletes its chunks for good.
fn forget(store: &ConversationStore, conversation_id: &str) {
    store
        .delete_conversation(conversation_id)
        .expect("conversation should move to Trash");
    store
        .forget_conversation(conversation_id)
        .expect("conversation should be forgotten");
}

/// Asserts the stored counters equal the real counts, and returns the stored state.
fn assert_in_step(connection: &rusqlite::Connection, moment: &str) -> String {
    let ((completed, total, state), real) = counters(connection);
    assert_eq!((completed, total), real, "counters drifted {moment}");
    state
}

#[test]
fn semantic_counters_follow_chunk_and_embedding_changes() {
    let store =
        ConversationStore::initialize(test_database_path()).expect("storage should initialize");
    let [early, kept, late] = ["early", "kept", "late"].map(|title| {
        let conversation = store
            .create_conversation(title)
            .expect("conversation should create");
        append_chunked_message(&store, &conversation.id);
        conversation
    });
    append_chunked_message(&store, &kept.id);
    let connection = store.open().expect("store should open");
    assert_eq!(assert_in_step(&connection, "after inserts"), "pending");

    // Embed two chunks (the first message's, unless two messages share a millisecond), then
    // forget the first conversation: the counters must still match.
    let mut embedder = FixtureEmbedder::new(EMBEDDING_DIMENSIONS);
    store
        .process_next_semantic_batch(&mut embedder, 2)
        .expect("semantic batch should succeed");
    assert_in_step(&connection, "after one batch");
    forget(&store, &early.id);
    assert_eq!(assert_in_step(&connection, "after a delete"), "pending");

    // Once every chunk is embedded, deleting more keeps the index ready.
    while store
        .process_next_semantic_batch(&mut embedder, 8)
        .expect("semantic batch should succeed")
        .is_some()
    {}
    assert_eq!(assert_in_step(&connection, "after indexing"), "ready");
    forget(&store, &late.id);
    assert_eq!(assert_in_step(&connection, "after forgetting"), "ready");

    let reset = store
        .reset_semantic_index()
        .expect("semantic index should reset");
    assert_eq!(reset.state, SemanticIndexState::Pending);
    assert_eq!(assert_in_step(&connection, "after a reset"), "pending");
}

/// One fixture chunk with no embedding record. Its source is its own id.
const INSERT_BARE_CHUNK: &str = "INSERT INTO memory_chunks
     (id, source_kind, source_id, profile_id, chunking_version, ordinal,
      start_character, end_character, text_content, content_sha256, source_created_at_ms)
     VALUES (?1, 'message', ?1, 'local', 1, 0, 0, 1, 'w', ?1, 1)";

/// The 64-character id of fixture chunk `index`.
fn chunk_id(index: usize) -> String {
    format!("{index:064x}")
}

/// Inserts `count` one-chunk fixture sources straight into `memory_chunks`, each with an
/// embedding record, so both tables the old triggers counted grow together.
fn insert_embedded_chunks(connection: &rusqlite::Connection, first: usize, count: usize) {
    // The text is as long as a real chunk's. It does not change what a count reads: `COUNT(*)`
    // walks each table's 64-character id index, about 50 entries a page.
    let text = "w".repeat(1_000);
    for index in first..first + count {
        let id = chunk_id(index);
        connection
            .execute(
                "INSERT INTO memory_chunks
                 (id, source_kind, source_id, profile_id, chunking_version, ordinal,
                  start_character, end_character, text_content, content_sha256,
                  source_created_at_ms)
                 VALUES (?1, 'message', ?1, 'local', 1, 0, 0, 1000, ?2, ?1, 1)",
                rusqlite::params![id, text],
            )
            .expect("fixture chunk should insert");
        connection
            .execute(
                "INSERT INTO memory_embedding_records
                 (chunk_id, content_sha256, embedding_version, model_variant, dimensions,
                  chunking_version, index_generation, embedded_at_ms)
                 VALUES (?1, ?1, 1, 'fixture', 768, 1, 1, 1)",
                [&id],
            )
            .expect("fixture embedding record should insert");
    }
}

/// Counts the page fetches (cache hits plus misses) one statement makes, its triggers included.
/// `COUNT(*)` is a single virtual-machine step however big the table is, so the step count used
/// by the lexical cost test cannot see it; the pages it walks can.
fn pages_read(connection: &rusqlite::Connection, sql: &str, id: &str) -> i64 {
    let read_so_far = || {
        let (mut hits, mut misses, mut highwater) = (0, 0, 0);
        // SAFETY: the handle belongs to `connection`, which outlives these calls, and
        // `sqlite3_db_status` only reads counters into the three local integers.
        unsafe {
            let handle = connection.handle();
            rusqlite::ffi::sqlite3_db_status(
                handle,
                rusqlite::ffi::SQLITE_DBSTATUS_CACHE_HIT,
                &mut hits,
                &mut highwater,
                0,
            );
            rusqlite::ffi::sqlite3_db_status(
                handle,
                rusqlite::ffi::SQLITE_DBSTATUS_CACHE_MISS,
                &mut misses,
                &mut highwater,
                0,
            );
        }
        i64::from(hits) + i64::from(misses)
    };
    let before = read_so_far();
    connection
        .execute(sql, [id])
        .expect("measured statement should run");
    read_so_far() - before
}

#[test]
fn changing_one_chunk_does_not_count_the_whole_semantic_index() {
    let store =
        ConversationStore::initialize(test_database_path()).expect("storage should initialize");
    let connection = store.open().expect("store should open");
    let delete = "DELETE FROM memory_chunks WHERE id = ?1";

    insert_embedded_chunks(&connection, 0, 100);
    let small = (
        pages_read(&connection, delete, &chunk_id(0)),
        pages_read(&connection, INSERT_BARE_CHUNK, &chunk_id(1_000_000)),
    );
    insert_embedded_chunks(&connection, 100, 2_000);
    let large = (
        pages_read(&connection, delete, &chunk_id(1)),
        pages_read(&connection, INSERT_BARE_CHUNK, &chunk_id(1_000_001)),
    );

    // The schema-18 triggers counted whole indexes: about 165 more page fetches for a delete and
    // about 45 for an insert at the larger size, well past double.
    assert!(
        large.0 < small.0 * 2,
        "deleting one chunk read {} pages at about 100 rows but {} at about 2,100",
        small.0,
        large.0
    );
    assert!(
        large.1 < small.1 * 2,
        "adding one chunk read {} pages at about 100 rows but {} at about 2,100",
        small.1,
        large.1
    );
    // The fixture adds embedding records directly, without the recount each real batch does,
    // so only the chunk total is expected to be exact here.
    let ((_, total, _), (_, real_total)) = counters(&connection);
    assert_eq!(total, real_total);
}

#[test]
fn migration_28_recounts_drifted_counters() {
    let path = test_database_path();
    let store = ConversationStore::initialize(path.clone()).expect("storage should initialize");
    let conversation = store
        .create_conversation("Semantic counter upgrade")
        .expect("conversation should create");
    append_chunked_message(&store, &conversation.id);
    store
        .process_next_semantic_batch(&mut FixtureEmbedder::new(EMBEDDING_DIMENSIONS), 2)
        .expect("semantic batch should succeed");
    let connection = store.open().expect("store should open");
    // A current store relabelled as version 27, with both counters off: running migration 28
    // again must recount them.
    connection
        .execute_batch(
            "UPDATE memory_semantic_metadata SET completed_chunks = 0, total_chunks = 999;
             DELETE FROM schema_migrations WHERE version >= 28; PRAGMA user_version = 27;",
        )
        .expect("fixture should become a version 27 store");
    drop(connection);
    drop(store);

    let store = ConversationStore::initialize(path).expect("version 27 should upgrade");
    let connection = store.open().expect("store should open");
    assert_in_step(&connection, "after the upgrade");
}

#[test]
fn deleting_a_chunk_settles_the_state_and_clears_a_stale_error() {
    let store =
        ConversationStore::initialize(test_database_path()).expect("storage should initialize");
    let connection = store.open().expect("store should open");
    // Chunks 0 and 1 are embedded, 2 and 3 are not. The fixture adds records without the recount
    // a real batch does, so set the completed count by hand, next to a stale failure.
    insert_embedded_chunks(&connection, 0, 2);
    for index in 2..4 {
        connection
            .execute(INSERT_BARE_CHUNK, [chunk_id(index)])
            .expect("fixture chunk should insert");
    }
    connection
        .execute(
            "UPDATE memory_semantic_metadata
             SET completed_chunks = 2, state = 'failed', error_code = 'stale'",
            [],
        )
        .expect("fixture progress should set");
    let state_after_deleting = |index: usize| {
        connection
            .execute("DELETE FROM memory_chunks WHERE id = ?1", [chunk_id(index)])
            .expect("chunk should delete");
        let error_code: Option<String> = connection
            .query_row(
                "SELECT error_code FROM memory_semantic_metadata",
                [],
                |row| row.get(0),
            )
            .expect("error code should load");
        assert_eq!(error_code, None);
        assert_in_step(&connection, "after deleting one chunk")
    };

    // One chunk still waits for its embedding, then none does, then no chunk is left at all.
    assert_eq!(state_after_deleting(3), "pending");
    assert_eq!(state_after_deleting(2), "ready");
    assert_eq!(state_after_deleting(1), "ready");
    assert_eq!(state_after_deleting(0), "ready");
}

#[test]
fn a_drifted_counter_cannot_fail_a_delete() {
    let store =
        ConversationStore::initialize(test_database_path()).expect("storage should initialize");
    let conversation = store
        .create_conversation("Drifted counters")
        .expect("conversation should create");
    append_chunked_message(&store, &conversation.id);
    let connection = store.open().expect("store should open");
    // Claim every chunk is embedded when none is: without the guard, taking one from the total
    // would break `total_chunks >= completed_chunks` and fail the user's Forget.
    connection
        .execute(
            "UPDATE memory_semantic_metadata SET completed_chunks = total_chunks",
            [],
        )
        .expect("counters should drift");

    forget(&store, &conversation.id);

    // The next index pass recounts, which ends the drift.
    store
        .process_next_semantic_batch(&mut FixtureEmbedder::new(EMBEDDING_DIMENSIONS), 8)
        .expect("semantic pass should succeed");
    assert_eq!(assert_in_step(&connection, "after the next pass"), "ready");
}
