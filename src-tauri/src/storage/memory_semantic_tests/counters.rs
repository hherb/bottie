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

    // Embed two chunks, which are the oldest message's, then forget it: both counters must drop.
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

/// Inserts `count` one-chunk fixture sources straight into `memory_chunks`, each with an
/// embedding record, so both tables the old triggers counted grow together.
fn insert_embedded_chunks(connection: &rusqlite::Connection, first: usize, count: usize) {
    // Long text spreads the rows over many pages, so a whole-table count shows in the page tally.
    let text = "w".repeat(1_000);
    for index in first..first + count {
        let id = format!("{index:064x}");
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

/// Counts the database pages one statement reads from SQLite's page cache, its triggers
/// included. `COUNT(*)` is a single virtual-machine step however big the table is, so the step
/// count used by the lexical cost test cannot see it; the pages it walks can.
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
    let insert = "INSERT INTO memory_chunks
                  (id, source_kind, source_id, profile_id, chunking_version, ordinal,
                   start_character, end_character, text_content, content_sha256,
                   source_created_at_ms)
                  VALUES (?1, 'message', ?1, 'local', 1, 0, 0, 1, 'w', ?1, 1)";
    let fresh_id = |index: usize| format!("{:064x}", 1_000_000 + index);

    insert_embedded_chunks(&connection, 0, 100);
    let small = (
        pages_read(&connection, delete, &format!("{:064x}", 0)),
        pages_read(&connection, insert, &fresh_id(0)),
    );
    insert_embedded_chunks(&connection, 100, 2_000);
    let large = (
        pages_read(&connection, delete, &format!("{:064x}", 1)),
        pages_read(&connection, insert, &fresh_id(1)),
    );

    // Two whole-table counts would read hundreds of pages more at the larger size.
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
    let connection = store.open().expect("store should open");
    // A version 27 store with counters off by some rows: the upgrade must recount them once.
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
