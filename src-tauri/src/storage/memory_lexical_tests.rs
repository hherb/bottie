//! Native SQLite FTS5 lexical-memory contract tests.

use std::fs;

use super::{
    ConversationStore, MessageState, NewProviderRun, NewStoredMessage, ProviderRunState,
    RunBlockKind, StoredReasoningEffort, StoredRole,
    memory_lexical::{MemoryLexicalFilters, MemorySourceKind},
    tests::{process_pending_attachments, test_database_path},
};

/// Appends one final fixture message without retained files.
fn append_message(
    store: &ConversationStore,
    conversation_id: &str,
    role: StoredRole,
    text: &str,
    reasoning: Option<&str>,
) -> super::StoredMessage {
    store
        .append_message_with_attachments(
            NewStoredMessage {
                conversation_id: conversation_id.into(),
                role,
                text: text.into(),
                reasoning: reasoning.map(str::to_owned),
                state: MessageState::Final,
                provider_id: None,
                model_id: None,
            },
            &[],
        )
        .expect("memory fixture message should append")
}

#[test]
fn migration_backfills_final_message_text_without_reasoning() {
    let path = test_database_path();
    let store = ConversationStore::initialize(path.clone()).expect("storage should initialize");
    let conversation = store
        .create_conversation("Lexical migration")
        .expect("conversation should create");
    append_message(
        &store,
        &conversation.id,
        StoredRole::Assistant,
        "Visible migration marigold",
        Some("private migration chrysanthemum"),
    );
    let connection = store.open().expect("store should open");
    connection
        .execute_batch(super::tools::REMOVE_TOOL_AUDIT_SCHEMA_FOR_TEST)
        .expect("tool audit columns should be removable in the fixture");
    connection
        .execute_batch(super::memory_semantic::REMOVE_MEMORY_SEMANTIC_SCHEMA_FOR_TEST)
        .expect("semantic schema should be removable in the fixture");
    connection
        .execute_batch(super::memory_chunks::REMOVE_MEMORY_CHUNK_SCHEMA_FOR_TEST)
        .expect("chunk schema should be removable in the fixture");
    connection
        .execute_batch(super::memory_lexical::REMOVE_LEXICAL_SCHEMA_FOR_TEST)
        .expect("lexical schema should be removable in the fixture");
    connection
        .execute_batch(
            "DROP TABLE generated_asset_sources;
             DROP TABLE generated_image_requests;
             DROP TABLE generated_assets;
             DROP TABLE conversation_retention_policies;
             DROP TABLE conversation_memory_preferences;",
        )
        .expect("later memory preference schema should be removable in the fixture");
    connection
        .execute("DELETE FROM schema_migrations WHERE version >= 16", [])
        .expect("lexical and later migration records should be removable");
    connection
        .pragma_update(None, "user_version", 15)
        .expect("fixture version should rewind");
    drop(connection);
    drop(store);

    let upgraded =
        ConversationStore::initialize(path).expect("version fifteen store should upgrade");
    let visible = upgraded
        .search_memory_lexically("marigold", MemoryLexicalFilters::default())
        .expect("visible text should search");
    let reasoning = upgraded
        .search_memory_lexically("chrysanthemum", MemoryLexicalFilters::default())
        .expect("reasoning query should search safely");

    assert_eq!(
        upgraded
            .status()
            .expect("status should load")
            .schema_version,
        super::CURRENT_SCHEMA_VERSION
    );
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].source_kind, MemorySourceKind::Message);
    assert!(reasoning.is_empty());
}

#[test]
fn indexes_only_terminal_message_answers_and_aggregates_streamed_deltas() {
    let store =
        ConversationStore::initialize(test_database_path()).expect("storage should initialize");
    let conversation = store
        .create_conversation("Streamed lexical source")
        .expect("conversation should create");
    let request = append_message(
        &store,
        &conversation.id,
        StoredRole::User,
        "Describe durable indexing",
        None,
    );
    let run_id = uuid::Uuid::new_v4().to_string();
    store
        .start_provider_run(NewProviderRun {
            id: run_id.clone(),
            conversation_id: conversation.id,
            request_message_id: request.id,
            provider_id: "ollama".into(),
            model_id: "fixture".into(),
            reasoning_effort: StoredReasoningEffort::Off,
            temperature: None,
            max_output_tokens: None,
        })
        .expect("provider run should start");
    store
        .checkpoint_provider_delta(&run_id, RunBlockKind::Text, "purple ")
        .expect("first delta should persist");
    store
        .checkpoint_provider_delta(&run_id, RunBlockKind::Text, "platypus")
        .expect("second delta should persist");

    assert!(
        store
            .search_memory_lexically("purple platypus", MemoryLexicalFilters::default())
            .expect("partial query should run")
            .is_empty()
    );

    store
        .finish_provider_run(&run_id, ProviderRunState::Completed, None, None)
        .expect("provider run should complete");
    let completed = store
        .search_memory_lexically("purple platypus", MemoryLexicalFilters::default())
        .expect("completed query should run");

    assert_eq!(completed.len(), 1);
    assert!(completed[0].snippet.contains("purple platypus"));
}

#[test]
fn searches_only_associated_ready_attachment_text() {
    let path = test_database_path();
    let source = path.with_file_name("field-notes.md");
    fs::write(&source, "# Field notes\nAmber kingfisher habitat").expect("fixture should write");
    let store = ConversationStore::initialize(path.clone()).expect("storage should initialize");
    let attachment = store
        .ingest_attachment(&source)
        .expect("attachment should ingest");
    process_pending_attachments(&store);

    assert!(
        store
            .search_memory_lexically("kingfisher", MemoryLexicalFilters::default())
            .expect("unassociated query should run")
            .is_empty()
    );

    let conversation = store
        .create_conversation("Field research")
        .expect("conversation should create");
    store
        .append_message_with_attachments(
            NewStoredMessage {
                conversation_id: conversation.id.clone(),
                role: StoredRole::User,
                text: "Keep these notes".into(),
                reasoning: None,
                state: MessageState::Final,
                provider_id: None,
                model_id: None,
            },
            std::slice::from_ref(&attachment.id),
        )
        .expect("attachment should associate");
    drop(store);

    let reopened = ConversationStore::initialize(path).expect("storage should reopen");
    let hits = reopened
        .search_memory_lexically(
            "amber kingfisher",
            MemoryLexicalFilters {
                source_kind: Some(MemorySourceKind::Attachment),
                conversation_id: Some(conversation.id),
                ..MemoryLexicalFilters::default()
            },
        )
        .expect("associated attachment should search");

    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].source_kind, MemorySourceKind::Attachment);
    assert_eq!(hits[0].source_id, attachment.id);
}

#[test]
fn ranks_with_bm25_and_applies_lifecycle_source_conversation_and_date_filters() {
    let store =
        ConversationStore::initialize(test_database_path()).expect("storage should initialize");
    let strong = store
        .create_conversation("Strong lexical match")
        .expect("conversation should create");
    let strong_message = append_message(
        &store,
        &strong.id,
        StoredRole::User,
        "orchard orchard orchard orchard harvest",
        None,
    );
    let weak = store
        .create_conversation("Weak lexical match")
        .expect("conversation should create");
    append_message(
        &store,
        &weak.id,
        StoredRole::User,
        "orchard harvest notes with many unrelated words added here",
        None,
    );
    let trashed = store
        .create_conversation("Trashed lexical match")
        .expect("conversation should create");
    append_message(
        &store,
        &trashed.id,
        StoredRole::User,
        "orchard orchard orchard orchard orchard harvest",
        None,
    );
    store
        .delete_conversation(&trashed.id)
        .expect("conversation should move to trash");

    let ranked = store
        .search_memory_lexically("orchard harvest", MemoryLexicalFilters::default())
        .expect("ranked query should run");
    let filtered = store
        .search_memory_lexically(
            "orchard harvest",
            MemoryLexicalFilters {
                source_kind: Some(MemorySourceKind::Message),
                conversation_id: Some(weak.id.clone()),
                created_after_ms: Some(0),
                created_before_ms: Some(i64::MAX),
                limit: 5,
            },
        )
        .expect("filtered query should run");

    assert_eq!(ranked.len(), 2);
    assert_eq!(ranked[0].source_id, strong_message.id);
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].source_kind, MemorySourceKind::Message);
}

#[test]
fn normalizes_fts_syntax_and_enforces_native_query_and_result_bounds() {
    let store =
        ConversationStore::initialize(test_database_path()).expect("storage should initialize");
    for index in 0..55 {
        let conversation = store
            .create_conversation(&format!("Bounded memory {index}"))
            .expect("conversation should create");
        append_message(
            &store,
            &conversation.id,
            StoredRole::User,
            &format!("shared lexical token item {index}"),
            None,
        );
    }

    let empty = store
        .search_memory_lexically(" \n ", MemoryLexicalFilters::default())
        .expect("empty query should succeed");
    let syntax = store
        .search_memory_lexically("shared OR \"unterminated", MemoryLexicalFilters::default())
        .expect("operator-shaped text should be escaped");
    let bounded = store
        .search_memory_lexically("shared lexical", MemoryLexicalFilters::default())
        .expect("bounded query should succeed");
    let too_long = store.search_memory_lexically(&"x".repeat(201), MemoryLexicalFilters::default());

    assert!(empty.is_empty());
    assert!(syntax.is_empty());
    assert_eq!(bounded.len(), 50);
    assert_eq!(
        too_long.expect_err("long query should fail").code,
        "invalid_request"
    );
}

/// Inserts `count` final one-block messages straight into SQLite, with every trigger in place,
/// so the lexical index holds one row per message. Ids are `<prefix>-<n>`.
fn insert_indexed_messages(
    connection: &rusqlite::Connection,
    conversation_id: &str,
    branch_id: &str,
    prefix: &str,
    first_sequence: usize,
    count: usize,
) {
    for index in 0..count {
        let message_id = format!("{prefix}-{index}");
        connection
            .execute(
                "INSERT INTO messages
                 (id, conversation_id, branch_id, role, state, created_at_ms, sequence)
                 VALUES (?1, ?2, ?3, 'user', 'final', 1, ?4)",
                rusqlite::params![
                    message_id,
                    conversation_id,
                    branch_id,
                    (first_sequence + index) as i64
                ],
            )
            .expect("cost fixture message should insert");
        connection
            .execute(
                "INSERT INTO message_blocks (id, message_id, ordinal, block_type, text_content)
                 VALUES (?1, ?2, 0, 'text', 'ordinary indexed words')",
                rusqlite::params![format!("{message_id}-block"), message_id],
            )
            .expect("cost fixture block should insert");
    }
}

/// Counts the SQLite virtual-machine steps one statement takes, its triggers included. Unlike a
/// timing, this count is the same on every machine, so it can show how cost grows with size.
fn vm_steps(connection: &rusqlite::Connection, sql: &str, id: &str) -> u64 {
    use std::sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    };
    let steps = Arc::new(AtomicU64::new(0));
    let counter = Arc::clone(&steps);
    connection
        .progress_handler(
            1,
            Some(move || {
                counter.fetch_add(1, Ordering::Relaxed);
                false
            }),
        )
        .expect("progress handler should install");
    connection
        .execute(sql, [id])
        .expect("measured statement should run");
    connection
        .progress_handler(1, None::<fn() -> bool>)
        .expect("progress handler should clear");
    steps.load(Ordering::Relaxed)
}

#[test]
fn removing_one_indexed_message_does_not_scan_the_whole_lexical_index() {
    let store =
        ConversationStore::initialize(test_database_path()).expect("storage should initialize");
    let conversation = store
        .create_conversation("Lexical cost")
        .expect("conversation should create");
    let connection = store.open().expect("store should open");
    let (conversation_id, branch_id) = (&conversation.id, &conversation.current_branch_id);

    insert_indexed_messages(&connection, conversation_id, branch_id, "small", 0, 100);
    let small = vm_steps(&connection, "DELETE FROM messages WHERE id = ?1", "small-0");
    insert_indexed_messages(&connection, conversation_id, branch_id, "large", 100, 2_000);
    let large = vm_steps(&connection, "DELETE FROM messages WHERE id = ?1", "small-1");

    // A scan of the index would make the second delete about twenty times dearer.
    assert!(
        large < small * 2,
        "deleting one message took {small} steps at 99 rows but {large} at 2,098"
    );
    let remaining: i64 = connection
        .query_row("SELECT COUNT(*) FROM memory_lexical_index", [], |row| {
            row.get(0)
        })
        .expect("index rows should count");
    assert_eq!(remaining, 2_098);
}

#[test]
fn migration_27_maps_existing_index_rows_and_keeps_them_in_step() {
    let path = test_database_path();
    let store = ConversationStore::initialize(path.clone()).expect("storage should initialize");
    let conversation = store
        .create_conversation("Lexical rowid upgrade")
        .expect("conversation should create");
    let kept = append_message(
        &store,
        &conversation.id,
        StoredRole::User,
        "kept lupin",
        None,
    );
    let removed = append_message(
        &store,
        &conversation.id,
        StoredRole::User,
        "gone tansy",
        None,
    );
    let connection = store.open().expect("store should open");
    // Put back schema 16's index and triggers, as a version 26 store has them.
    connection
        .execute_batch(&format!(
            "{}{}DELETE FROM schema_migrations WHERE version >= 27; PRAGMA user_version = 26;",
            super::memory_lexical::REMOVE_LEXICAL_SCHEMA_FOR_TEST,
            super::memory_lexical_migration::MIGRATION_16,
        ))
        .expect("fixture should become a version 26 store");
    drop(connection);
    drop(store);

    let store = ConversationStore::initialize(path).expect("version 26 should upgrade");
    let connection = store.open().expect("store should open");
    let unmapped = |connection: &rusqlite::Connection| -> i64 {
        connection
            .query_row(
                "SELECT COUNT(*) FROM memory_lexical_index
                 LEFT JOIN memory_lexical_rows ON memory_lexical_rows.row_id = memory_lexical_index.rowid
                 WHERE memory_lexical_rows.source_id IS NOT memory_lexical_index.source_id",
                [],
                |row| row.get(0),
            )
            .expect("unmapped rows should count")
    };
    assert_eq!(unmapped(&connection), 0);

    connection
        .execute("DELETE FROM messages WHERE id = ?1", [&removed.id])
        .expect("message should delete");
    connection
        .execute(
            "UPDATE message_blocks SET text_content = 'kept yarrow' WHERE message_id = ?1",
            [&kept.id],
        )
        .expect("block should update");
    let search = |query| {
        store
            .search_memory_lexically(query, MemoryLexicalFilters::default())
            .expect("search should run")
            .len()
    };
    assert_eq!(
        (search("tansy"), search("lupin"), search("yarrow")),
        (0, 0, 1)
    );
    let mapped_ids: Vec<String> = connection
        .prepare("SELECT source_id FROM memory_lexical_rows")
        .and_then(|mut statement| {
            statement
                .query_map([], |row| row.get(0))?
                .collect::<Result<_, _>>()
        })
        .expect("mapping rows should list");
    assert_eq!(mapped_ids, vec![kept.id]);
    assert_eq!(unmapped(&connection), 0);
}
