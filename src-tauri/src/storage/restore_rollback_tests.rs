//! Tests for putting the pre-restore safety copy back after a failed restore (#272).

use rusqlite::Connection;

use super::backup::roll_back_live_database;
use super::*;

/// Counts the conversations a raw connection holds, to see which data the live file carries.
fn conversation_count(connection: &Connection) -> i64 {
    connection
        .query_row("SELECT COUNT(*) FROM conversations", [], |row| row.get(0))
        .expect("conversations should count")
}

#[test]
fn rollback_puts_the_safety_copy_back_into_the_live_database() {
    let live_path = tests::test_database_path();
    let safety_path = live_path.with_file_name("bottie-pre-restore.sqlite3");
    let live = ConversationStore::initialize(live_path).expect("live storage should initialize");
    live.create_conversation("Keep this conversation")
        .expect("live conversation should be created");
    live.backup_to(&safety_path)
        .expect("safety copy should be written");
    // A row the safety copy lacks stands in for half-applied backup data.
    live.create_conversation("Half-restored data")
        .expect("half-restored conversation should be created");
    let mut connection = live.open().expect("live store should open");

    roll_back_live_database(&mut connection, &safety_path).expect("rollback should succeed");

    assert_eq!(conversation_count(&connection), 1);
}

#[test]
fn rollback_fails_loudly_when_the_safety_copy_is_gone() {
    let live_path = tests::test_database_path();
    let missing = live_path.with_file_name("vanished-pre-restore.sqlite3");
    let live = ConversationStore::initialize(live_path).expect("live storage should initialize");
    live.create_conversation("Half-restored data")
        .expect("live conversation should be created");
    let mut connection = live.open().expect("live store should open");

    let error = roll_back_live_database(&mut connection, &missing)
        .expect_err("a missing safety copy must not read as a rollback");

    assert_eq!(error, StorageError::restore_rollback_failed());
    // A create-on-open source would have restored an empty database over the live one.
    assert!(!missing.exists());
    assert_eq!(conversation_count(&connection), 1);
}

#[test]
fn rollback_failure_message_points_to_the_safety_copy() {
    let error = StorageError::restore_rollback_failed();

    assert_eq!(error.code, "internal");
    assert!(error.message.contains("safety copy"));
    assert_ne!(error, StorageError::restore());
}
