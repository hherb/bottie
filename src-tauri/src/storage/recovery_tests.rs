//! Corrupt-store detection and guided-recovery contract tests.

use std::fs;

use super::*;

#[test]
fn corrupt_startup_enters_recovery_without_exposing_the_store_to_commands() {
    let path = tests::test_database_path();
    fs::write(&path, b"not a sqlite database").expect("corrupt fixture should be written");

    let startup = ConversationStore::initialize_for_app(path)
        .expect("corruption should become a recoverable startup state");
    let status = startup
        .store
        .recovery_status()
        .expect("recovery status should load");
    let error = startup
        .store
        .list_conversations()
        .expect_err("conversation access must remain paused");

    assert!(startup.recovery_required);
    assert_eq!(
        status.state,
        recovery::StorageRecoveryState::RecoveryRequired
    );
    assert_eq!(status.automatic_backup_count, 0);
    assert_eq!(status.latest_automatic_backup_at_ms, None);
    assert_eq!(error.code, "recovery_required");
}

#[test]
fn recovery_status_counts_only_verified_managed_automatic_backups() {
    const SNAPSHOT_AT_MS: i64 = 86_400_000;

    let live_path = tests::test_database_path();
    let store =
        ConversationStore::initialize(live_path.clone()).expect("storage should initialize");
    store
        .create_conversation("Verified recovery point")
        .expect("conversation should be created");
    store
        .rotate_automatic_backups_at(SNAPSHOT_AT_MS)
        .expect("automatic backup should be created");
    let automatic_directory = live_path
        .parent()
        .expect("live database should have a parent")
        .join("automatic-backups");
    fs::write(
        automatic_directory.join(format!(
            "bottie-auto-{}-{}.sqlite3",
            SNAPSHOT_AT_MS + 1,
            uuid::Uuid::new_v4()
        )),
        b"not sqlite",
    )
    .expect("invalid managed-looking backup should be written");
    drop(store);
    super::database_files::remove_database_files(&live_path);
    fs::write(&live_path, b"damaged live store").expect("live store should be corrupted");

    let startup = ConversationStore::initialize_for_app(live_path)
        .expect("corruption should become a recoverable startup state");
    let status = startup
        .store
        .recovery_status()
        .expect("recovery status should load");

    assert_eq!(status.automatic_backup_count, 1);
    assert_eq!(status.latest_automatic_backup_at_ms, Some(SNAPSHOT_AT_MS));
}

#[test]
fn latest_automatic_backup_recovers_corrupt_store_and_preserves_damaged_bytes() {
    const SNAPSHOT_AT_MS: i64 = 86_400_000;

    let live_path = tests::test_database_path();
    let store =
        ConversationStore::initialize(live_path.clone()).expect("storage should initialize");
    let conversation = store
        .create_conversation("Return after recovery")
        .expect("conversation should be created");
    let attachment_source = live_path.with_file_name("recovery-notes.txt");
    fs::write(&attachment_source, b"portable recovery attachment")
        .expect("attachment source should be written");
    let attachment = tests::completed_ingestion(
        &store,
        store
            .ingest_attachment(&attachment_source)
            .expect("recovery attachment should ingest"),
    );
    store
        .add_conversation_attachments(&conversation.id, &[attachment.id.clone()])
        .expect("recovery attachment should enter conversation scope");
    store
        .rotate_automatic_backups_at(SNAPSHOT_AT_MS)
        .expect("automatic backup should be created");
    fs::write(
        store.attachment_blob_path(&attachment.sha256),
        b"damaged attachment bytes",
    )
    .expect("live attachment bytes should be damaged after the snapshot");
    drop(store);
    super::database_files::remove_database_files(&live_path);
    let damaged_bytes = b"damaged live store";
    let damaged_wal = b"damaged wal";
    let damaged_shm = b"damaged shared memory";
    fs::write(&live_path, damaged_bytes).expect("live store should be corrupted");
    fs::write(sidecar_path(&live_path, "-wal"), damaged_wal)
        .expect("damaged WAL should be written");
    fs::write(sidecar_path(&live_path, "-shm"), damaged_shm)
        .expect("damaged shared memory should be written");

    let startup = ConversationStore::initialize_for_app(live_path)
        .expect("corruption should become a recoverable startup state");
    let observed_wal = fs::read(sidecar_path(&startup.store.path, "-wal"))
        .expect("startup WAL should remain available");
    let observed_shm = fs::read(sidecar_path(&startup.store.path, "-shm"))
        .expect("startup shared memory should remain available");
    let preservation = startup
        .store
        .restore_preservation_path()
        .expect("a private preservation target should be available");
    let restored_at_ms = startup
        .store
        .restore_latest_automatic_backup(&preservation)
        .expect("the verified automatic backup should restore");
    let status = startup
        .store
        .recovery_status()
        .expect("recovered status should load");
    let conversations = startup
        .store
        .list_conversations()
        .expect("conversation access should resume");
    let recovered_conversation = startup
        .store
        .open_conversation(&conversation.id)
        .expect("recovered conversation should reopen");
    let preserved_live = preservation.join("bottie.sqlite3");
    let restored_attachment = startup.store.attachment_blob_path(&attachment.sha256);
    let preserved_attachment = preservation
        .join("attachments")
        .join("blobs")
        .join(&attachment.sha256[..2])
        .join(&attachment.sha256);

    assert_eq!(restored_at_ms, SNAPSHOT_AT_MS);
    assert_eq!(status.state, recovery::StorageRecoveryState::Ready);
    assert_eq!(conversations[0].id, conversation.id);
    assert_eq!(recovered_conversation.attachments[0].id, attachment.id);
    assert_eq!(
        fs::read(restored_attachment).expect("portable attachment should recover"),
        b"portable recovery attachment"
    );
    assert_eq!(
        fs::read(preserved_attachment).expect("damaged attachment should be preserved"),
        b"damaged attachment bytes"
    );
    assert_eq!(
        fs::read(preserved_live).expect("damaged database should be preserved"),
        damaged_bytes
    );
    assert_eq!(
        fs::read(preservation.join("bottie.sqlite3-wal")).expect("damaged WAL should be preserved"),
        observed_wal
    );
    assert_eq!(
        fs::read(preservation.join("bottie.sqlite3-shm"))
            .expect("damaged shared memory should be preserved"),
        observed_shm
    );
}

/// Resolves one SQLite sidecar path without assuming the database path is Unicode.
fn sidecar_path(database: &std::path::Path, suffix: &str) -> std::path::PathBuf {
    let mut sidecar = database.as_os_str().to_os_string();
    sidecar.push(suffix);
    sidecar.into()
}

#[test]
fn restoring_into_a_corrupt_store_reports_no_files_left_out_of_the_preserved_copy() {
    let live_path = tests::test_database_path();
    let store =
        ConversationStore::initialize(live_path.clone()).expect("storage should initialize");
    let backup_path = live_path.with_file_name("older.sqlite3");
    store.backup_to(&backup_path).expect("backup should save");
    drop(store);
    super::database_files::remove_database_files(&live_path);
    fs::write(&live_path, b"damaged live store").expect("live store should be corrupted");
    let startup = ConversationStore::initialize_for_app(live_path)
        .expect("corruption should become a recoverable startup state");
    let preservation = startup
        .store
        .restore_preservation_path()
        .expect("a private preservation target should be available");

    // Recovery moves the damaged files aside rather than copying them, so it leaves none out (#269).
    let skipped = startup
        .store
        .restore_from(&backup_path, &preservation)
        .expect("a manual restore should recover the corrupt store");

    assert!(startup.recovery_required);
    assert_eq!(skipped, SkippedFiles::default());
    startup
        .store
        .list_conversations()
        .expect("conversation access should resume");
}

#[test]
fn preserved_bundle_rollback_puts_every_file_back() {
    let root = tests::test_database_path().with_file_name("put-back");
    let preservation = root.join("bottie-damaged-data");
    fs::create_dir_all(&preservation).expect("preservation folder should be created");
    let moved = vec![
        (
            root.join("bottie.sqlite3"),
            preservation.join("bottie.sqlite3"),
        ),
        (
            root.join("bottie.sqlite3-wal"),
            preservation.join("bottie.sqlite3-wal"),
        ),
    ];
    for (_, destination) in &moved {
        fs::write(destination, b"damaged").expect("preserved file should be written");
    }

    recovery::rollback_preserved_bundle(&moved).expect("put-back should succeed");

    assert!(moved.iter().all(|(source, _)| source.exists()));
}

#[test]
fn preserved_bundle_rollback_reports_a_failed_put_back_and_tries_the_rest() {
    let root = tests::test_database_path().with_file_name("put-back");
    let preservation = root.join("bottie-damaged-data");
    fs::create_dir_all(&preservation).expect("preservation folder should be created");
    let kept = (
        root.join("bottie.sqlite3"),
        preservation.join("bottie.sqlite3"),
    );
    fs::write(&kept.1, b"damaged").expect("preserved file should be written");
    // Nothing at this destination, so its put-back rename fails, as a locked file would.
    let lost = (
        root.join("bottie.sqlite3-wal"),
        preservation.join("bottie.sqlite3-wal"),
    );

    let error = recovery::rollback_preserved_bundle(&[kept.clone(), lost])
        .expect_err("a failed put-back must not read as data left as it was (#276)");

    assert_eq!(error, StorageError::recovery_rollback_failed());
    assert!(kept.0.exists(), "the other files are still put back");
}

#[test]
fn recovery_rollback_failure_message_points_to_the_damaged_data_folder() {
    let error = StorageError::recovery_rollback_failed();

    assert_eq!(error.code, "internal");
    assert!(error.message.contains("damaged-data folder"));
    assert_ne!(error, StorageError::restore());
    assert_ne!(error, StorageError::restore_rollback_failed());
}

#[test]
fn recovery_retry_works_when_a_failed_put_back_left_the_live_path_empty() {
    let backup = tests::test_database_path();
    let source = ConversationStore::initialize(backup.clone()).expect("backup should initialize");
    source
        .create_conversation("Backed up")
        .expect("conversation should be created");
    drop(source);
    let live_path = tests::test_database_path();
    fs::write(&live_path, b"damaged live store").expect("live store should be corrupted");
    let startup = ConversationStore::initialize_for_app(live_path.clone())
        .expect("corruption should become a recoverable startup state");
    // A failed put-back (#276) strands the damaged files in their folder and leaves nothing here.
    fs::remove_file(&live_path).expect("damaged file should be moved away");
    let preservation = startup
        .store
        .restore_preservation_path()
        .expect("a damaged-data folder should be chosen");

    startup
        .store
        .restore_from(&backup, &preservation)
        .expect("retrying in the same session must not dead-end");

    let titles: Vec<_> = startup
        .store
        .list_conversations()
        .expect("conversation access should resume")
        .into_iter()
        .map(|conversation| conversation.title)
        .collect();
    assert_eq!(titles, ["Backed up"]);
}

#[test]
fn recovery_failures_never_claim_a_pre_restore_safety_copy() {
    // Recovery preserves the damaged files instead of writing a safety copy.
    for error in [
        StorageError::recovery_failed(),
        StorageError::recovery_rollback_failed(),
    ] {
        assert!(!error.message.contains("safety copy"), "{}", error.message);
        assert!(
            !error.message.contains("Relaunch"),
            "a relaunch keeps the store paused; only a restore fixes it"
        );
    }
}

const SNAPSHOT_AT_MS: i64 = 86_400_000;

/// A store left paused by a restore that did not finish (#283): an automatic snapshot at `SNAPSHOT_AT_MS` holding
/// "Snapshot", and a safety copy stamped `copy_at_ms` holding "Snapshot" and "Safety copy", which the marker names.
fn interrupted_restore_beside_a_snapshot(
    copy_at_ms: i64,
) -> (std::path::PathBuf, std::path::PathBuf) {
    let live_path = tests::test_database_path();
    let store =
        ConversationStore::initialize(live_path.clone()).expect("storage should initialize");
    store
        .create_conversation("Snapshot")
        .expect("conversation should be created");
    store
        .rotate_automatic_backups_at(SNAPSHOT_AT_MS)
        .expect("automatic backup should be created");
    store
        .create_conversation("Safety copy")
        .expect("conversation should be created");
    let copy = live_path.with_file_name(format!(
        "bottie-pre-restore-{copy_at_ms}-{}.sqlite3",
        uuid::Uuid::new_v4()
    ));
    store.backup_to(&copy).expect("safety copy should be saved");
    recovery_marker::write_recovery_marker(&live_path, Some(&copy))
        .expect("marker should be written");
    (live_path, copy)
}

/// Relaunches `live_path` and returns its recovery count and newest recovery point.
fn offered_recovery_points(live_path: &std::path::Path) -> (usize, Option<i64>) {
    let startup = ConversationStore::initialize_for_app(live_path.to_path_buf())
        .expect("a marked store should start in recovery");
    assert!(startup.recovery_required);
    let status = startup
        .store
        .recovery_status()
        .expect("recovery status should load");
    (
        status.automatic_backup_count,
        status.latest_automatic_backup_at_ms,
    )
}

#[test]
fn an_interrupted_restores_safety_copy_is_offered_newest_first_beside_snapshots() {
    let (newer, _) = interrupted_restore_beside_a_snapshot(SNAPSHOT_AT_MS + 1);
    assert_eq!(
        offered_recovery_points(&newer),
        (2, Some(SNAPSHOT_AT_MS + 1))
    );
    let startup = ConversationStore::initialize_for_app(newer).expect("recovery startup");
    let preservation = startup
        .store
        .restore_preservation_path()
        .expect("damaged-data folder");
    let restored_at_ms = startup
        .store
        .restore_latest_automatic_backup(&preservation)
        .expect("the safety copy should restore");
    assert_eq!(restored_at_ms, SNAPSHOT_AT_MS + 1);
    assert_eq!(
        startup
            .store
            .list_conversations()
            .expect("conversations should list")
            .len(),
        2,
        "the newer safety copy, not the snapshot, came back"
    );

    let (older, _) = interrupted_restore_beside_a_snapshot(1);
    assert_eq!(offered_recovery_points(&older), (2, Some(SNAPSHOT_AT_MS)));
}

#[test]
fn a_marked_safety_copy_that_is_missing_damaged_or_a_link_is_not_offered() {
    let (damaged, copy) = interrupted_restore_beside_a_snapshot(SNAPSHOT_AT_MS + 1);
    fs::write(&copy, b"not sqlite").expect("safety copy should be damaged");
    assert_eq!(offered_recovery_points(&damaged), (1, Some(SNAPSHOT_AT_MS)));

    let (missing, copy) = interrupted_restore_beside_a_snapshot(SNAPSHOT_AT_MS + 1);
    fs::remove_file(&copy).expect("safety copy should be removed");
    assert_eq!(offered_recovery_points(&missing), (1, Some(SNAPSHOT_AT_MS)));

    #[cfg(unix)]
    {
        let (linked, copy) = interrupted_restore_beside_a_snapshot(SNAPSHOT_AT_MS + 1);
        let real = copy.with_extension("real");
        fs::rename(&copy, &real).expect("safety copy should move");
        std::os::unix::fs::symlink(&real, &copy).expect("link should be created");
        assert_eq!(offered_recovery_points(&linked), (1, Some(SNAPSHOT_AT_MS)));
    }
}

#[test]
fn an_unreadable_snapshot_folder_does_not_hide_the_marked_safety_copy() {
    let (live_path, _) = interrupted_restore_beside_a_snapshot(1);
    let automatic_directory =
        automatic_backup::automatic_backup_directory(&live_path).expect("snapshot folder path");
    fs::remove_dir_all(&automatic_directory).expect("snapshot folder should be removed");
    fs::write(&automatic_directory, b"not a folder").expect("listing should now fail");

    assert_eq!(offered_recovery_points(&live_path), (1, Some(1)));
}
