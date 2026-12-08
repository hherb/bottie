//! Tests for putting the pre-restore safety copy back after a failed restore (#272).

use std::fs;

use rusqlite::Connection;

use super::backup::{roll_back_live_database, rollback_attachment_install};
use super::*;

/// Counts the conversations a raw connection holds, to see which data the live file carries.
fn conversation_count(connection: &Connection) -> i64 {
    connection
        .query_row("SELECT COUNT(*) FROM conversations", [], |row| row.get(0))
        .expect("conversations should count")
}

/// Counts the portable-payload tables a connection still holds.
fn portable_table_count(connection: &Connection) -> i64 {
    connection
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name LIKE 'bottie_portable_%'",
            [],
            |row| row.get(0),
        )
        .expect("portable tables should count")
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
    assert_eq!(portable_table_count(&connection), 0);
    drop(connection);
    let reopened =
        ConversationStore::initialize(live.path.clone()).expect("rolled-back store should reopen");
    let titles: Vec<_> = reopened
        .list_conversations()
        .expect("rolled-back conversations should list")
        .into_iter()
        .map(|conversation| conversation.title)
        .collect();
    assert_eq!(titles, ["Keep this conversation"]);
}

#[test]
fn rollback_fails_loudly_when_the_safety_copy_is_damaged() {
    let live_path = tests::test_database_path();
    let damaged = live_path.with_file_name("damaged-pre-restore.sqlite3");
    fs::write(&damaged, b"not a sqlite database at all").expect("damaged copy should be written");
    let live = ConversationStore::initialize(live_path).expect("live storage should initialize");
    live.create_conversation("Half-restored data")
        .expect("live conversation should be created");
    let mut connection = live.open().expect("live store should open");

    let error = roll_back_live_database(&mut connection, &damaged)
        .expect_err("a damaged safety copy must not read as a rollback");

    assert_eq!(error, StorageError::restore_rollback_failed());
    assert_eq!(conversation_count(&connection), 1);
}

#[test]
fn restore_that_fails_at_the_live_step_rolls_back_and_reports_a_plain_failure() {
    let live = ConversationStore::initialize(tests::test_database_path())
        .expect("live storage should initialize");
    live.create_conversation("Keep this conversation")
        .expect("live conversation should be created");
    let safety_path = live.path.with_file_name("bottie-pre-restore.sqlite3");
    let backup_path = live.path.with_file_name("large-page-backup.sqlite3");
    // A WAL destination refuses a backup with another page size, so the live restore step fails.
    let source_path = live
        .path
        .with_file_name("large-page")
        .join("bottie.sqlite3");
    fs::create_dir_all(source_path.parent().expect("source should have a parent"))
        .expect("source directory should be created");
    Connection::open(&source_path)
        .and_then(|connection| connection.execute_batch("PRAGMA page_size = 8192; VACUUM;"))
        .expect("source page size should be set");
    let source = ConversationStore::initialize(source_path).expect("source should initialize");
    source
        .create_conversation("Conversation from backup")
        .expect("backup conversation should be created");
    source
        .backup_to(&backup_path)
        .expect("backup should be created");

    let error = live
        .restore_from(&backup_path, &safety_path)
        .expect_err("a page-size mismatch should fail the live restore");

    assert_eq!(error, StorageError::restore());
    // The rollback worked, so the store stays usable (#274).
    assert!(!live.is_recovery_required());
    let titles: Vec<_> = live
        .list_conversations()
        .expect("live conversations should list")
        .into_iter()
        .map(|conversation| conversation.title)
        .collect();
    assert_eq!(titles, ["Keep this conversation"]);
    let connection = live.open().expect("live store should open");
    assert_eq!(portable_table_count(&connection), 0);
}

#[test]
fn attachment_rollback_puts_the_previous_root_back() {
    let root = tests::test_database_path().with_file_name("roots");
    let live = root.join("attachments");
    let rollback = root.join(".bottie-attachment-rollback");
    fs::create_dir_all(&live).expect("live root should be created");
    fs::write(live.join("from-backup"), b"backup").expect("backup file should be written");
    fs::create_dir_all(&rollback).expect("rollback root should be created");
    fs::write(rollback.join("original"), b"original").expect("original file should be written");

    rollback_attachment_install(&live, &rollback).expect("rollback should succeed");

    assert!(live.join("original").exists());
    assert!(!live.join("from-backup").exists());
    assert!(!rollback.exists());
}

#[test]
fn attachment_rollback_fails_loudly_when_the_root_cannot_be_replaced() {
    let root = tests::test_database_path().with_file_name("roots");
    // A file where the root belongs cannot be removed as a directory or renamed over by one.
    let live = root.join("attachments");
    let rollback = root.join(".bottie-attachment-rollback");
    fs::create_dir_all(&rollback).expect("rollback root should be created");
    fs::write(rollback.join("original"), b"original").expect("original file should be written");
    fs::write(&live, b"not a directory").expect("blocking file should be written");

    let error = rollback_attachment_install(&live, &rollback)
        .expect_err("a root left replaced must not read as rolled back");

    assert_eq!(error, StorageError::restore_rollback_failed());
    assert!(rollback.join("original").exists());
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

#[test]
fn failed_rollback_pauses_the_store_for_recovery() {
    let live = ConversationStore::initialize(tests::test_database_path())
        .expect("live storage should initialize");

    let result = live.require_recovery_after_failed_rollback(Err::<(), _>(
        StorageError::restore_rollback_failed(),
    ));

    assert_eq!(result, Err(StorageError::restore_rollback_failed()));
    assert!(live.is_recovery_required());
    let error = live
        .list_conversations()
        .expect_err("a half-restored store must not hand out connections (#274)");
    assert_eq!(error.code, "recovery_required");
}

#[test]
fn plain_restore_failure_leaves_the_store_usable() {
    let live = ConversationStore::initialize(tests::test_database_path())
        .expect("live storage should initialize");

    let result = live.require_recovery_after_failed_rollback(Err::<(), _>(StorageError::restore()));

    assert_eq!(result, Err(StorageError::restore()));
    assert!(!live.is_recovery_required());
    live.list_conversations()
        .expect("a rolled-back store stays usable");
}

#[test]
fn restoring_the_safety_copy_resumes_a_store_paused_after_a_failed_rollback() {
    let live = ConversationStore::initialize(tests::test_database_path())
        .expect("live storage should initialize");
    live.create_conversation("Keep this conversation")
        .expect("live conversation should be created");
    let safety_path = live.path.with_file_name("bottie-pre-restore.sqlite3");
    live.backup_to(&safety_path)
        .expect("safety copy should be written");
    live.create_conversation("Half-restored data")
        .expect("half-restored conversation should be created");
    live.require_recovery();
    let preservation = live
        .restore_preservation_path()
        .expect("a damaged-data folder should be chosen");

    live.restore_from(&safety_path, &preservation)
        .expect("the safety copy should restore through recovery");

    assert!(!live.is_recovery_required());
    let titles: Vec<_> = live
        .list_conversations()
        .expect("restored conversations should list")
        .into_iter()
        .map(|conversation| conversation.title)
        .collect();
    assert_eq!(titles, ["Keep this conversation"]);
    // The half-restored bundle is kept, not deleted, in case the user needs it.
    let live_name = live.path.file_name().expect("live path should name a file");
    assert!(preservation.join(live_name).exists());
}

#[test]
fn a_restore_worker_unwinding_after_the_safety_copy_pauses_the_store() {
    let live = ConversationStore::initialize(tests::test_database_path())
        .expect("live storage should initialize");
    let safety_path = live.path.with_file_name("bottie-pre-restore.sqlite3");
    fs::write(&safety_path, b"safety copy").expect("safety copy should be written");
    let worker = live.clone();

    std::thread::spawn(move || {
        let _unwinding = worker.pause_if_unwinding(&safety_path);
        panic!("restore worker stopped mid-restore");
    })
    .join()
    .expect_err("the worker should have panicked");

    // The live store may hold part of the backup, so it must not hand out connections (#275).
    assert!(live.is_recovery_required());
    assert!(
        super::recovery_marker::recovery_marker_exists(&live.path),
        "#277: the pause must survive a relaunch"
    );
}

#[test]
fn a_restore_worker_unwinding_before_the_safety_copy_leaves_the_store_usable() {
    let live = ConversationStore::initialize(tests::test_database_path())
        .expect("live storage should initialize");
    let safety_path = live.path.with_file_name("bottie-pre-restore.sqlite3");
    let worker = live.clone();

    std::thread::spawn(move || {
        let _unwinding = worker.pause_if_unwinding(&safety_path);
        panic!("restore worker stopped while staging");
    })
    .join()
    .expect_err("the worker should have panicked");

    assert!(!live.is_recovery_required(), "nothing live was changed yet");
}

#[test]
fn a_restore_worker_finishing_normally_leaves_the_store_usable() {
    let live = ConversationStore::initialize(tests::test_database_path())
        .expect("live storage should initialize");
    let safety_path = live.path.with_file_name("bottie-pre-restore.sqlite3");
    fs::write(&safety_path, b"safety copy").expect("safety copy should be written");

    drop(live.pause_if_unwinding(&safety_path));

    assert!(!live.is_recovery_required());
}
