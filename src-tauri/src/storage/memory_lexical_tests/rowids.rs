//! Schema 27 rowid-mapping tests: the lexical triggers stay in step with `memory_lexical_rows`
//! and touch one index row instead of scanning the whole index (#308).

use super::{
    super::{
        ConversationStore, MessageState, NewStoredMessage, StoredRole,
        memory_lexical::{MemoryLexicalFilters, MemorySourceKind},
        tests::{process_pending_attachments, test_database_path},
    },
    append_message,
};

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
fn changing_one_indexed_message_does_not_scan_the_whole_lexical_index() {
    let store =
        ConversationStore::initialize(test_database_path()).expect("storage should initialize");
    let conversation = store
        .create_conversation("Lexical cost")
        .expect("conversation should create");
    let connection = store.open().expect("store should open");
    let (conversation_id, branch_id) = (&conversation.id, &conversation.current_branch_id);

    // Deleting a message and streaming a new block into one are the two trigger paths #308 timed.
    let delete = "DELETE FROM messages WHERE id = ?1";
    let add_block = "INSERT INTO message_blocks (id, message_id, ordinal, block_type, text_content)
                     VALUES (?1 || '-extra', ?1, 1, 'text', 'more indexed words')";
    insert_indexed_messages(&connection, conversation_id, branch_id, "small", 0, 100);
    let small = (
        vm_steps(&connection, delete, "small-0"),
        vm_steps(&connection, add_block, "small-1"),
    );
    insert_indexed_messages(&connection, conversation_id, branch_id, "large", 100, 2_000);
    let large = (
        vm_steps(&connection, delete, "small-2"),
        vm_steps(&connection, add_block, "small-3"),
    );

    // A scan of the index would make each step about twenty times dearer at the larger size.
    assert!(
        large.0 < small.0 * 2,
        "deleting one message took {} steps at about 100 rows but {} at about 2,100",
        small.0,
        large.0
    );
    assert!(
        large.1 < small.1 * 2,
        "adding one block took {} steps at about 100 rows but {} at about 2,100",
        small.1,
        large.1
    );
    let remaining: i64 = connection
        .query_row("SELECT COUNT(*) FROM memory_lexical_index", [], |row| {
            row.get(0)
        })
        .expect("index rows should count");
    assert_eq!(remaining, 2_098);
}

/// Counts lexical index rows whose rowid has no mapping row for the same source. A stray row
/// makes a later trigger reuse its rowid and fail the write that fired it.
fn unmapped(connection: &rusqlite::Connection) -> i64 {
    connection
        .query_row(
            "SELECT COUNT(*) FROM memory_lexical_index
             LEFT JOIN memory_lexical_rows ON memory_lexical_rows.row_id = memory_lexical_index.rowid
             WHERE memory_lexical_rows.source_id IS NOT memory_lexical_index.source_id",
            [],
            |row| row.get(0),
        )
        .expect("unmapped rows should count")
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
            super::super::memory_lexical::REMOVE_LEXICAL_SCHEMA_FOR_TEST,
            super::super::memory_lexical_migration::MIGRATION_16,
        ))
        .expect("fixture should become a version 26 store");
    // A duplicate row for one source, which the upgrade must drop rather than leave unmapped.
    connection
        .execute(
            "INSERT INTO memory_lexical_index SELECT * FROM memory_lexical_index WHERE source_id = ?1",
            [&kept.id],
        )
        .expect("fixture duplicate should insert");
    drop(connection);
    drop(store);

    let store = ConversationStore::initialize(path).expect("version 26 should upgrade");
    let connection = store.open().expect("store should open");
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
#[test]
fn attachment_triggers_keep_index_rows_mapped_through_reextraction_and_removal() {
    let path = test_database_path();
    let source = path.with_file_name("rowid-notes.md");
    std::fs::write(&source, "# Notes\nCobalt heron sighting").expect("fixture should write");
    let store = ConversationStore::initialize(path).expect("storage should initialize");
    let attachment = store
        .ingest_attachment(&source)
        .expect("attachment should ingest");
    process_pending_attachments(&store);
    let conversation = store
        .create_conversation("Attachment rowids")
        .expect("conversation should create");
    store
        .append_message_with_attachments(
            NewStoredMessage {
                conversation_id: conversation.id,
                role: StoredRole::User,
                text: "See the notes".into(),
                reasoning: None,
                state: MessageState::Final,
                provider_id: None,
                model_id: None,
            },
            std::slice::from_ref(&attachment.id),
        )
        .expect("attachment should associate");
    let connection = store.open().expect("store should open");
    let search = |query| {
        store
            .search_memory_lexically(
                query,
                MemoryLexicalFilters {
                    source_kind: Some(MemorySourceKind::Attachment),
                    ..MemoryLexicalFilters::default()
                },
            )
            .expect("search should run")
            .len()
    };
    let attachment_rows = |table: &str, column: &str| -> i64 {
        connection
            .query_row(
                &format!("SELECT COUNT(*) FROM {table} WHERE source_kind = 'attachment' AND {column} = ?1"),
                [&attachment.id],
                |row| row.get(0),
            )
            .expect("attachment rows should count")
    };
    assert_eq!((search("heron"), unmapped(&connection)), (1, 0));

    connection
        .execute(
            "UPDATE attachment_extractions SET text_content = 'Saffron egret' WHERE attachment_id = ?1",
            [&attachment.id],
        )
        .expect("extraction should update");
    assert_eq!((search("heron"), search("egret")), (0, 1));
    assert_eq!(attachment_rows("memory_lexical_index", "source_id"), 1);
    assert_eq!(unmapped(&connection), 0);

    connection
        .execute(
            "DELETE FROM attachment_extractions WHERE attachment_id = ?1",
            [&attachment.id],
        )
        .expect("extraction should delete");
    assert_eq!(attachment_rows("memory_lexical_index", "source_id"), 0);
    assert_eq!(attachment_rows("memory_lexical_rows", "source_id"), 0);
    assert_eq!(unmapped(&connection), 0);
}
