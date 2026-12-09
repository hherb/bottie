//! Manual and automatic SQLite-backup contract tests.

use std::fs;

use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};
use rusqlite::Connection;
use sha2::{Digest, Sha256};

use super::*;

/// Writes and ingests one attachment beside an isolated backup fixture.
fn ingest_backup_fixture(
    store: &ConversationStore,
    name: &str,
    bytes: &[u8],
) -> IngestedAttachment {
    let source = store.path.with_file_name(name);
    fs::write(&source, bytes).expect("attachment fixture should be written");
    let ingested = store
        .ingest_attachment(&source)
        .expect("attachment fixture should ingest");
    tests::completed_ingestion(store, ingested)
}

/// Encodes a small valid PNG so backup coverage includes a ready derivative.
fn backup_png_fixture() -> Vec<u8> {
    let pixels = vec![127_u8; 2 * 2 * 4];
    let mut encoded = Vec::new();
    PngEncoder::new(&mut encoded)
        .write_image(&pixels, 2, 2, ExtendedColorType::Rgba8)
        .expect("PNG fixture should encode");
    encoded
}

#[test]
fn creates_a_consistent_independently_readable_backup_without_changing_live_state() {
    let source_path = tests::test_database_path();
    let backup_path = source_path.with_file_name("bottie-backup.sqlite3");
    let store =
        ConversationStore::initialize(source_path.clone()).expect("storage should initialize");
    let conversation = store
        .create_conversation("Backup snapshot")
        .expect("conversation should be created");
    store
        .append_message(NewStoredMessage {
            conversation_id: conversation.id.clone(),
            role: StoredRole::User,
            text: "Retain committed WAL content".into(),
            reasoning: None,
            state: MessageState::Final,
            provider_id: None,
            model_id: None,
        })
        .expect("message should append");

    store
        .backup_to(&backup_path)
        .expect("online backup should complete");

    let backup = Connection::open(&backup_path).expect("backup should open independently");
    let integrity: String = backup
        .pragma_query_value(None, "quick_check", |row| row.get(0))
        .expect("backup integrity should be readable");
    let backed_up_text: String = backup
        .query_row(
            "SELECT message_blocks.text_content
             FROM message_blocks JOIN messages ON messages.id = message_blocks.message_id
             WHERE messages.conversation_id = ?1 AND message_blocks.block_type = 'text'",
            [&conversation.id],
            |row| row.get(0),
        )
        .expect("committed message should exist in the backup");
    let selected = store
        .load_last_open_conversation()
        .expect("live selection should load")
        .expect("live conversation should remain selected");

    assert_ne!(source_path, backup_path);
    assert_eq!(integrity, "ok");
    assert_eq!(backed_up_text, "Retain committed WAL content");
    assert_eq!(selected.id, conversation.id);
}

#[test]
fn embeds_and_verifies_original_attachment_blobs_and_ready_derivatives() {
    let source_path = tests::test_database_path();
    let backup_path = source_path.with_file_name("bottie-portable-backup.sqlite3");
    let store = ConversationStore::initialize(source_path).expect("storage should initialize");
    let document = ingest_backup_fixture(&store, "notes.txt", b"portable attachment notes");
    let image_bytes = backup_png_fixture();
    let image = ingest_backup_fixture(&store, "diagram.png", &image_bytes);
    let mut image_variant_bytes = image_bytes;
    image_variant_bytes.extend_from_slice(b"trailing source variation");
    let image_variant = ingest_backup_fixture(&store, "diagram-variant.png", &image_variant_bytes);
    let connection = store.open().expect("store should open");
    let normalized_sha256 = |attachment_id: &str| {
        connection
            .query_row(
                "SELECT normalized_sha256 FROM attachment_image_normalizations
                 WHERE attachment_id = ?1",
                [attachment_id],
                |row| row.get::<_, String>(0),
            )
            .expect("ready normalization should have an identity")
    };

    assert_ne!(image.id, image_variant.id);
    assert_eq!(
        normalized_sha256(&image.id),
        normalized_sha256(&image_variant.id)
    );
    drop(connection);

    store
        .backup_to(&backup_path)
        .expect("portable backup should complete");
    let copied_backup = backup_path
        .parent()
        .expect("backup should have a parent")
        .join("copied")
        .join("portable.sqlite3");
    fs::create_dir_all(copied_backup.parent().expect("copy should have a parent"))
        .expect("copy directory should be created");
    fs::copy(&backup_path, &copied_backup).expect("single backup file should copy independently");

    let backup = Connection::open(&copied_backup).expect("copied portable backup should open");
    let manifest: (String, i64) = backup
        .query_row(
            "SELECT format, version FROM bottie_portable_manifest",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("portable manifest should exist");
    let document_bytes: Vec<u8> = backup
        .query_row(
            "SELECT content FROM bottie_portable_attachment_blobs WHERE sha256 = ?1",
            [&document.sha256],
            |row| row.get(0),
        )
        .expect("document bytes should be embedded");
    let derivative: (String, Vec<u8>) = backup
        .query_row(
            "SELECT sha256, content FROM bottie_portable_image_derivatives",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("ready normalized derivative should be embedded");
    let derivative_count: i64 = backup
        .query_row(
            "SELECT COUNT(*) FROM bottie_portable_image_derivatives",
            [],
            |row| row.get(0),
        )
        .expect("deduplicated derivative count should be readable");

    assert_eq!(manifest, ("bottie-portable-backup".into(), 2));
    assert!(!sidecar_path(&backup_path, "-wal").exists());
    assert!(!sidecar_path(&backup_path, "-shm").exists());
    assert_eq!(document_bytes, b"portable attachment notes");
    assert_eq!(derivative_count, 1);
    assert_eq!(format!("{:x}", Sha256::digest(&derivative.1)), derivative.0);
    assert_eq!(
        image.normalization.byte_size,
        Some(derivative.1.len() as u64)
    );
}

/// Resolves one SQLite sidecar path without assuming a Unicode database path.
fn sidecar_path(database: &std::path::Path, suffix: &str) -> std::path::PathBuf {
    let mut sidecar = database.as_os_str().to_os_string();
    sidecar.push(suffix);
    sidecar.into()
}

#[test]
fn rejects_the_live_database_as_its_own_backup_destination() {
    let source_path = tests::test_database_path();
    let store =
        ConversationStore::initialize(source_path.clone()).expect("storage should initialize");

    let error = store
        .backup_to(&source_path)
        .expect_err("the live database path must be rejected");

    assert_eq!(error.code, "invalid_request");
    assert_eq!(
        error.message,
        "Choose a different location for the Bottie backup."
    );
}

#[test]
fn restores_a_valid_backup_after_preserving_the_live_store() {
    let live_path = tests::test_database_path();
    let backup_path = live_path.with_file_name("selected-backup.sqlite3");
    let safety_path = live_path.with_file_name("bottie-pre-restore.sqlite3");
    let live = ConversationStore::initialize(live_path).expect("live storage should initialize");
    let original = live
        .create_conversation("Current local conversation")
        .expect("live conversation should be created");
    let backup_source_path = live
        .path
        .with_file_name("backup-source")
        .join("bottie.sqlite3");
    let backup_source =
        ConversationStore::initialize(backup_source_path).expect("backup source should initialize");
    let restored = backup_source
        .create_conversation("Conversation from backup")
        .expect("backup conversation should be created");
    backup_source
        .backup_to(&backup_path)
        .expect("selected backup should be created");

    live.restore_from(&backup_path, &safety_path)
        .expect("valid backup should restore");

    let restored_conversations = live
        .list_conversations()
        .expect("restored conversations should list");
    let safety = ConversationStore::initialize(safety_path).expect("safety copy should reopen");
    let preserved_conversations = safety
        .list_conversations()
        .expect("preserved conversations should list");
    let restored_selection = live
        .load_last_open_conversation()
        .expect("restored selection should load")
        .expect("backup selection should be preserved");
    let preserved_selection = safety
        .load_last_open_conversation()
        .expect("safety selection should load")
        .expect("live selection should be preserved");
    assert_eq!(restored_conversations.len(), 1);
    assert_eq!(restored_conversations[0].id, restored.id);
    assert_eq!(restored_selection.id, restored.id);
    assert_eq!(preserved_conversations.len(), 1);
    assert_eq!(preserved_conversations[0].id, original.id);
    assert_eq!(preserved_selection.id, original.id);
}

#[test]
fn restores_portable_attachment_bytes_and_preserves_the_previous_bytes_in_the_safety_copy() {
    let live_path = tests::test_database_path();
    let backup_path = live_path.with_file_name("portable-selected-backup.sqlite3");
    let safety_path = live_path.with_file_name("portable-pre-restore.sqlite3");
    let live = ConversationStore::initialize(live_path).expect("live storage should initialize");
    let previous = ingest_backup_fixture(&live, "previous.txt", b"previous local bytes");
    let backup_source_path = live
        .path
        .with_file_name("portable-backup-source")
        .join("bottie.sqlite3");
    let backup_source =
        ConversationStore::initialize(backup_source_path).expect("backup source should initialize");
    let restored_attachment =
        ingest_backup_fixture(&backup_source, "restored.txt", b"restored portable bytes");
    let restored_conversation = backup_source
        .create_conversation("Portable restore")
        .expect("backup conversation should be created");
    backup_source
        .add_conversation_attachments(&restored_conversation.id, &[restored_attachment.id.clone()])
        .expect("restored attachment should enter conversation scope");
    backup_source
        .backup_to(&backup_path)
        .expect("portable backup should be created");

    live.restore_from(&backup_path, &safety_path)
        .expect("portable backup should restore");

    let restored = live
        .load_conversation(&restored_conversation.id)
        .expect("restored conversation should load");
    let safety = Connection::open(&safety_path).expect("portable safety copy should open");
    let preserved_bytes: Vec<u8> = safety
        .query_row(
            "SELECT content FROM bottie_portable_attachment_blobs WHERE sha256 = ?1",
            [&previous.sha256],
            |row| row.get(0),
        )
        .expect("previous attachment bytes should be preserved");

    assert_eq!(restored.attachments[0].id, restored_attachment.id);
    assert_eq!(
        fs::read(live.attachment_blob_path(&restored_attachment.sha256))
            .expect("restored attachment bytes should exist"),
        b"restored portable bytes"
    );
    assert_eq!(preserved_bytes, b"previous local bytes");
    assert!(!live.attachment_blob_path(&previous.sha256).exists());
}

#[test]
fn a_portable_restore_that_cannot_save_its_marker_leaves_the_attachments_alone() {
    // #289 (1): the marker must be written before the attachment folder is swapped, or a kill in between would
    // leave swapped attachments, the old database and no pause.
    let live = ConversationStore::initialize(tests::test_database_path())
        .expect("live storage should initialize");
    let previous = ingest_backup_fixture(&live, "previous.txt", b"previous local bytes");
    let backup_source = ConversationStore::initialize(
        live.path
            .with_file_name("marker-backup-source")
            .join("bottie.sqlite3"),
    )
    .expect("backup source should initialize");
    ingest_backup_fixture(&backup_source, "restored.txt", b"restored portable bytes");
    let backup_path = live.path.with_file_name("marker-portable-backup.sqlite3");
    backup_source
        .backup_to(&backup_path)
        .expect("portable backup should be created");
    let safety_path = live.pre_restore_backup_path().expect("safety path");

    super::fault_seam::with_faults(&[super::fault_seam::Fault::WriteMarker], || {
        live.restore_from(&backup_path, &safety_path)
    })
    .expect_err("an unguarded restore must not start");

    assert_eq!(
        fs::read(live.attachment_blob_path(&previous.sha256))
            .expect("the previous attachment bytes should still be live"),
        b"previous local bytes"
    );
}

#[test]
fn rejects_a_backup_with_tampered_portable_bytes_without_changing_live_state() {
    let live_path = tests::test_database_path();
    let backup_path = live_path.with_file_name("tampered-portable-backup.sqlite3");
    let safety_path = live_path.with_file_name("unused-pre-restore.sqlite3");
    let live = ConversationStore::initialize(live_path).expect("live storage should initialize");
    let original = live
        .create_conversation("Keep live state")
        .expect("live conversation should be created");
    let source_path = live
        .path
        .with_file_name("tampered-source")
        .join("bottie.sqlite3");
    let source = ConversationStore::initialize(source_path).expect("source should initialize");
    ingest_backup_fixture(&source, "tampered.txt", b"original portable bytes");
    source
        .backup_to(&backup_path)
        .expect("portable backup should complete");
    Connection::open(&backup_path)
        .expect("portable backup should open")
        .execute(
            "UPDATE bottie_portable_attachment_blobs SET content = X'00'",
            [],
        )
        .expect("portable payload should be tampered");

    let error = live
        .restore_from(&backup_path, &safety_path)
        .expect_err("tampered portable bytes must be rejected");

    assert_eq!(error.code, "invalid_request");
    assert_eq!(
        live.list_conversations()
            .expect("live conversations should list")[0]
            .id,
        original.id
    );
    assert!(!safety_path.exists());
}

#[test]
fn backup_verification_names_a_payload_fault_instead_of_a_generic_failure() {
    let store = ConversationStore::initialize(tests::test_database_path())
        .expect("storage should initialize");
    ingest_backup_fixture(&store, "verified.txt", b"bytes the payload check covers");
    let backup_path = store.path.with_file_name("verified-backup.sqlite3");
    store
        .backup_to(&backup_path)
        .expect("portable backup should complete");
    Connection::open(&backup_path)
        .expect("portable backup should open")
        .execute(
            "UPDATE bottie_portable_attachment_blobs SET content = X'00'",
            [],
        )
        .expect("portable payload should be tampered");

    // #263: the backup path keeps the payload check's cause rather than a bare "could not save".
    assert_eq!(
        super::backup::verify_backup(&backup_path)
            .expect_err("tampered bytes must fail verification")
            .message,
        "Bottie could not save the local data backup (the embedded files failed validation)."
    );
}

#[test]
fn restores_legacy_version_one_portable_attachment_backups() {
    let live_path = tests::test_database_path();
    let backup_path = live_path.with_file_name("legacy-portable-backup.sqlite3");
    let safety_path = live_path.with_file_name("legacy-portable-safety.sqlite3");
    let live = ConversationStore::initialize(live_path).expect("live storage should initialize");
    let source_path = live
        .path
        .with_file_name("legacy-portable-source")
        .join("bottie.sqlite3");
    let source = ConversationStore::initialize(source_path).expect("source should initialize");
    let attachment = ingest_backup_fixture(&source, "legacy.txt", b"legacy portable bytes");
    let conversation = source
        .create_conversation("Legacy portable backup")
        .expect("conversation should be created");
    source
        .add_conversation_attachments(&conversation.id, &[attachment.id.clone()])
        .expect("attachment should associate");
    source
        .backup_to(&backup_path)
        .expect("backup should complete");
    let backup = Connection::open(&backup_path).expect("backup should open");
    backup
        .execute_batch(
            "UPDATE bottie_portable_manifest SET version = 1;
             DROP TABLE bottie_portable_generated_asset_blobs;",
        )
        .expect("backup should be converted to the version-one contract");
    drop(backup);

    live.restore_from(&backup_path, &safety_path)
        .expect("legacy portable backup should restore");

    assert_eq!(
        fs::read(live.attachment_blob_path(&attachment.sha256))
            .expect("legacy attachment bytes should restore"),
        b"legacy portable bytes"
    );
}

#[test]
fn rejects_a_non_bottie_database_without_changing_the_live_store() {
    let live_path = tests::test_database_path();
    let invalid_path = live_path.with_file_name("unrelated.sqlite3");
    let safety_path = live_path.with_file_name("bottie-pre-restore.sqlite3");
    let live = ConversationStore::initialize(live_path).expect("live storage should initialize");
    let original = live
        .create_conversation("Keep this conversation")
        .expect("live conversation should be created");
    let unrelated = Connection::open(&invalid_path).expect("unrelated SQLite database should open");
    unrelated
        .execute("CREATE TABLE unrelated (value TEXT NOT NULL)", [])
        .expect("unrelated schema should be created");
    drop(unrelated);

    let error = live
        .restore_from(&invalid_path, &safety_path)
        .expect_err("an unrelated SQLite database must be rejected");

    let conversations = live
        .list_conversations()
        .expect("live conversations should still list");
    assert_eq!(error.code, "invalid_request");
    assert_eq!(error.message, "Choose a valid Bottie backup.");
    assert_eq!(conversations.len(), 1);
    assert_eq!(conversations[0].id, original.id);
    assert!(!safety_path.exists());
}

#[test]
fn creates_one_verified_automatic_backup_per_rolling_day() {
    const DAY_MS: i64 = 24 * 60 * 60 * 1_000;

    let live_path = tests::test_database_path();
    let store =
        ConversationStore::initialize(live_path.clone()).expect("storage should initialize");
    let conversation = store
        .create_conversation("Automatic backup")
        .expect("conversation should be created");
    store
        .append_message(NewStoredMessage {
            conversation_id: conversation.id,
            role: StoredRole::User,
            text: "Keep this daily snapshot".into(),
            reasoning: None,
            state: MessageState::Final,
            provider_id: None,
            model_id: None,
        })
        .expect("message should append");

    let first = store
        .rotate_automatic_backups_at(DAY_MS)
        .expect("first automatic backup should complete");
    let skipped = store
        .rotate_automatic_backups_at(DAY_MS * 2 - 1)
        .expect("a recent automatic backup should be reused");
    let second = store
        .rotate_automatic_backups_at(DAY_MS * 2)
        .expect("a full day should create another automatic backup");
    let paths = automatic_backup_paths(&live_path);
    let newest = Connection::open(paths.last().expect("a newest backup should exist"))
        .expect("automatic backup should open independently");
    let backed_up_text: String = newest
        .query_row(
            "SELECT text_content FROM message_blocks WHERE text_content = ?1",
            ["Keep this daily snapshot"],
            |row| row.get(0),
        )
        .expect("committed content should exist in the automatic backup");

    assert!(first.created);
    assert_eq!(first.retained, 1);
    assert!(!skipped.created);
    assert_eq!(skipped.retained, 1);
    assert!(second.created);
    assert_eq!(second.retained, 2);
    assert_eq!(paths.len(), 2);
    assert_eq!(backed_up_text, "Keep this daily snapshot");
}

#[test]
fn retains_seven_automatic_backups_without_pruning_other_files() {
    const DAY_MS: i64 = 24 * 60 * 60 * 1_000;
    const ROTATIONS: i64 = 9;

    let live_path = tests::test_database_path();
    let store =
        ConversationStore::initialize(live_path.clone()).expect("storage should initialize");
    let backup_directory = live_path
        .parent()
        .expect("test database should have a parent")
        .join("automatic-backups");
    fs::create_dir_all(&backup_directory).expect("automatic backup directory should exist");
    let unrelated = backup_directory.join("keep-me.sqlite3");
    let safety_copy = live_path.with_file_name("bottie-pre-restore-keep.sqlite3");
    fs::write(&unrelated, b"not managed by rotation").expect("unrelated file should be created");
    fs::write(&safety_copy, b"separate safety copy").expect("safety copy should be created");
    fs::create_dir(backup_directory.join("nested-folder"))
        .expect("nested folder should be created");

    let mut final_outcome = None;
    for day in 1..=ROTATIONS {
        final_outcome = Some(
            store
                .rotate_automatic_backups_at(day * DAY_MS)
                .expect("automatic rotation should complete"),
        );
    }

    let outcome = final_outcome.expect("rotation should produce an outcome");
    let paths = automatic_backup_paths(&live_path);
    assert!(outcome.created);
    // Folders and unmanaged files are read normally, so they must not raise the unreadable warning.
    assert_eq!(store.automatic_backup_folder_warning(), None);
    assert_eq!(outcome.retained, 7);
    assert_eq!(outcome.pruned, 1);
    assert_eq!(paths.len(), 7);
    assert!(unrelated.exists());
    assert!(safety_copy.exists());
}

#[test]
fn a_failed_prune_still_reports_the_new_snapshot_as_created() {
    const DAY_MS: i64 = 24 * 60 * 60 * 1_000;
    let live_path = tests::test_database_path();
    let store =
        ConversationStore::initialize(live_path.clone()).expect("storage should initialize");
    for day in 1..=7 {
        store
            .rotate_automatic_backups_at(day * DAY_MS)
            .expect("automatic rotation should complete");
    }

    let outcome = store
        .rotate_automatic_backups_with(8 * DAY_MS, |_| {
            Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
        })
        .expect("a failed prune must not fail the rotation (#230)");

    assert!(outcome.created);
    assert_eq!(outcome.retained, 7);
    assert_eq!(outcome.pruned, 0);
    assert_eq!(outcome.prune_failed, 1);
    let paths = automatic_backup_paths(&live_path);
    assert_eq!(paths.len(), 8);
    assert!(paths.iter().any(|path| {
        path.to_string_lossy()
            .contains(&format!("-{}-", 8 * DAY_MS))
    }));
    assert_eq!(
        outcome.prune_error,
        Some(std::io::ErrorKind::PermissionDenied)
    );
}

#[test]
fn a_rotation_that_creates_nothing_still_retries_and_reports_a_stuck_prune() {
    const DAY_MS: i64 = 24 * 60 * 60 * 1_000;
    let live_path = tests::test_database_path();
    let store =
        ConversationStore::initialize(live_path.clone()).expect("storage should initialize");
    for day in 1..=7 {
        store
            .rotate_automatic_backups_at(day * DAY_MS)
            .expect("automatic rotation should complete");
    }
    let deny =
        |_: &std::path::Path| Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
    store
        .rotate_automatic_backups_with(8 * DAY_MS, deny)
        .expect("a failed prune must not fail the rotation");

    // A launch an hour later finds a fresh snapshot: it creates nothing but still sees the stuck one (#235).
    let still_stuck = store
        .rotate_automatic_backups_with(8 * DAY_MS + 1, deny)
        .expect("a current rotation should complete");
    assert!(!still_stuck.created);
    assert_eq!(still_stuck.retained, 7);
    assert_eq!(still_stuck.prune_failed, 1);
    assert_eq!(
        still_stuck.prune_error,
        Some(std::io::ErrorKind::PermissionDenied)
    );
    assert_eq!(automatic_backup_paths(&live_path).len(), 8);

    let cleared = store
        .rotate_automatic_backups_at(8 * DAY_MS + 2)
        .expect("a current rotation should complete");
    assert!(!cleared.created);
    assert_eq!(cleared.pruned, 1);
    assert_eq!(cleared.prune_failed, 0);
    assert_eq!(automatic_backup_paths(&live_path).len(), 7);
    let (level, event, detail) = cleared.report();
    assert_eq!((level, event), ("info", "Automatic backups current"));
    assert!(
        detail.ends_with("; 1 expired snapshot(s) removed"),
        "{detail}"
    );
}

#[test]
fn a_failed_automatic_backup_names_the_step_and_its_io_cause() {
    let live_path = tests::test_database_path();
    let store =
        ConversationStore::initialize(live_path.clone()).expect("storage should initialize");
    // A regular file where the backup folder belongs makes creating the folder fail.
    let folder = live_path
        .parent()
        .expect("test database should have a parent")
        .join("automatic-backups");
    fs::write(&folder, b"not a folder").expect("blocking file should be written");

    let error = store
        .rotate_automatic_backups_at(24 * 60 * 60 * 1_000)
        .expect_err("rotation cannot create its folder");

    // Diagnostics must tell a full disk from a blocked folder (#255), so the step and io kind appear.
    let expected_kind = fs::create_dir_all(&folder)
        .expect_err("the folder is a file")
        .kind();
    assert_eq!(
        error.message,
        format!(
            "Bottie could not update its automatic local backups (creating the backup folder: {expected_kind})."
        )
    );
}

#[cfg(unix)]
#[test]
fn a_failed_automatic_snapshot_write_names_its_step_and_leaves_no_staging() {
    use std::os::unix::fs::PermissionsExt;

    let live_path = tests::test_database_path();
    let store =
        ConversationStore::initialize(live_path.clone()).expect("storage should initialize");
    let folder = live_path.with_file_name("automatic-backups");
    fs::create_dir_all(&folder).expect("backup folder should be created");
    // A read-only folder still lists, so only writing the snapshot into it fails.
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).expect("lock folder");
    if fs::write(folder.join("probe"), b"").is_ok() {
        // Root ignores directory permissions, so the write cannot be made to fail.
        return;
    }

    let error = store
        .rotate_automatic_backups_at(24 * 60 * 60 * 1_000)
        .expect_err("rotation cannot write into a read-only folder");

    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).expect("unlock folder");
    assert_eq!(
        error.message,
        "Bottie could not update its automatic local backups (writing the snapshot: Bottie could not save the local data backup (Error code 14: unable to open database file))."
    );
    assert_eq!(
        fs::read_dir(&folder).expect("folder should list").count(),
        0
    );
}

#[test]
fn a_sqlite_backup_failure_keeps_its_code_but_never_sqlites_free_text() {
    // SQLite's own message can name the database file, so only the code and its fixed text survive (#258).
    let full = rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_FULL),
        Some("disk full writing /Users/someone/private.sqlite3".to_owned()),
    );
    let error = StorageError::backup_sqlite(full);
    assert_eq!(
        error.message,
        "Bottie could not save the local data backup (Error code 13: database or disk is full)."
    );
    // A non-SQLite error has no safe code, so it keeps the generic message.
    assert_eq!(
        StorageError::backup_sqlite(rusqlite::Error::InvalidQuery),
        StorageError::backup()
    );
}

/// Lists only automatic snapshots recognized by Bottie's filename contract.
fn automatic_backup_paths(live_path: &std::path::Path) -> Vec<std::path::PathBuf> {
    let directory = live_path
        .parent()
        .expect("test database should have a parent")
        .join("automatic-backups");
    let mut paths = fs::read_dir(directory)
        .expect("automatic backup directory should be readable")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("bottie-auto-") && name.ends_with(".sqlite3"))
        })
        .collect::<Vec<_>>();
    paths.sort();
    paths
}

#[test]
fn failed_manual_backup_keeps_the_previous_backup_byte_identical() {
    let source_path = tests::test_database_path();
    let backup_path = source_path.with_file_name("bottie-previous-backup.sqlite3");
    let store =
        ConversationStore::initialize(source_path.clone()).expect("storage should initialize");
    let attachment = ingest_backup_fixture(&store, "kept.txt", b"previous backup bytes");
    store
        .backup_to(&backup_path)
        .expect("first backup should complete");
    let previous = fs::read(&backup_path).expect("previous backup should be readable");

    // A directory where the blob should be cannot be read, so the embed step fails. (A damaged
    // blob no longer fails the backup; it is left out and counted, #265.)
    let blob = store.attachment_blob_path(&attachment.sha256);
    fs::remove_file(&blob).expect("blob should delete");
    fs::create_dir(&blob).expect("a directory should replace the blob");
    store
        .backup_to(&backup_path)
        .expect_err("a backup with an unreadable blob must fail");

    assert_eq!(
        fs::read(&backup_path).expect("previous backup should survive"),
        previous
    );
    let leftovers = fs::read_dir(backup_path.parent().expect("backup directory"))
        .expect("backup directory should list")
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".part"))
        .count();
    assert_eq!(leftovers, 0, "a failed backup must not leave staging files");
}

#[test]
fn automatic_sweep_removes_abandoned_staging_but_keeps_recent_staging() {
    let live_path = tests::test_database_path();
    let store =
        ConversationStore::initialize(live_path.clone()).expect("storage should initialize");
    let backup_directory = live_path
        .parent()
        .expect("test database should have a parent")
        .join("automatic-backups");
    fs::create_dir_all(&backup_directory).expect("automatic backup directory should exist");
    let abandoned = backup_directory.join(".bottie-auto-staging-abandoned.sqlite3");
    let recent = backup_directory.join(".bottie-auto-staging-recent.sqlite3");
    fs::write(&abandoned, b"killed mid-backup").expect("abandoned staging should be written");
    fs::write(&recent, b"another process").expect("recent staging should be written");
    fs::File::options()
        .write(true)
        .open(&abandoned)
        .and_then(|file| {
            file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(7_200))
        })
        .expect("abandoned staging should be aged");

    assert_eq!(store.sweep_automatic_backup_staging().failed, 0);

    assert!(!abandoned.exists());
    assert!(recent.exists());
}

#[test]
fn manual_backup_sweeps_abandoned_backup_staging_but_keeps_recent_staging() {
    let store = ConversationStore::initialize(tests::test_database_path())
        .expect("storage should initialize");
    let staging = |suffix: &str| {
        store
            .path
            .with_file_name(format!(".bottie-backup-{}{suffix}", uuid::Uuid::new_v4()))
    };
    let abandoned = [staging(".part"), staging(".part-wal")];
    let recent = staging(".part");
    // The folder is the user's: a same-prefix file Bottie did not name must survive the sweep.
    let users_own = store.path.with_file_name(".bottie-backup-weekly.sqlite3");
    let hours = std::time::Duration::from_secs(2 * 60 * 60);
    for path in abandoned.iter().chain([&users_own]) {
        super::staging_sweep::tests::aged_file(path, hours);
    }
    super::staging_sweep::tests::aged_file(&recent, std::time::Duration::from_secs(60));

    let sweep = sweep_manual_backup_staging(&store.path.with_file_name("swept-backup.sqlite3"));

    assert_eq!(
        sweep,
        super::staging_sweep::StagingSweep {
            removed: 2,
            failed: 0
        }
    );
    assert!(abandoned.iter().all(|path| !path.exists()));
    assert!(recent.exists(), "another backup may still be writing");
    assert!(users_own.exists());
}

#[cfg(unix)]
#[test]
fn automatic_staging_sweep_reports_entries_it_could_not_remove() {
    use std::os::unix::fs::PermissionsExt;

    let live_path = tests::test_database_path();
    let store =
        ConversationStore::initialize(live_path.clone()).expect("storage should initialize");
    let staging = live_path.with_file_name("automatic-backups/.bottie-auto-staging-stuck");
    let locked = staging.join("locked");
    fs::create_dir_all(&locked).expect("staging should be created");
    fs::write(locked.join("part"), b"killed mid-backup").expect("staging file should be written");
    // A read-only directory keeps its file, so the abandoned entry cannot be deleted.
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).expect("lock staging");
    if fs::write(locked.join("probe"), b"").is_ok() {
        // Root ignores directory permissions, so nothing here can be made undeletable.
        return;
    }
    fs::File::open(&staging)
        .and_then(|dir| {
            dir.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(7_200))
        })
        .expect("abandoned staging should be aged");

    let sweep = store.sweep_automatic_backup_staging();
    let rotation = store
        .rotate_automatic_backups_at(24 * 60 * 60 * 1_000)
        .expect("a stuck staging entry must not block the backup");

    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).expect("unlock staging");
    assert_eq!(sweep.failed, 1);
    assert!(rotation.created);
}

#[cfg(unix)]
#[test]
fn manual_backup_staging_sweep_reports_files_it_could_not_remove() {
    use std::os::unix::fs::PermissionsExt;

    let folder = tests::test_database_path().with_file_name("locked-backups");
    fs::create_dir_all(&folder).expect("backup folder should be created");
    let stuck = folder.join(format!(".bottie-backup-{}.part", uuid::Uuid::new_v4()));
    super::staging_sweep::tests::aged_file(&stuck, std::time::Duration::from_secs(7_200));
    // A read-only folder keeps its files, so the abandoned staging cannot be deleted.
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).expect("lock folder");
    if fs::write(folder.join("probe"), b"").is_ok() {
        // Root ignores directory permissions, so nothing here can be made undeletable.
        return;
    }

    let sweep = sweep_manual_backup_staging(&folder.join("bottie-backup.sqlite3"));

    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).expect("unlock folder");
    assert_eq!(sweep.failed, 1);
    assert!(stuck.exists());
}

#[test]
fn only_a_safety_copy_name_yields_a_timestamp() {
    let name = "bottie-pre-restore-1733650000000-0b1c2d3e-aaaa-bbbb-cccc-111122223333.sqlite3";
    assert_eq!(
        backup::safety_copy_timestamp_ms(name),
        Some(1_733_650_000_000)
    );
    assert_eq!(backup::safety_copy_timestamp_ms("bottie.sqlite3"), None);
    assert_eq!(
        backup::safety_copy_timestamp_ms("bottie-pre-restore-x-y.sqlite3"),
        None
    );
    assert_eq!(
        backup::safety_copy_timestamp_ms("bottie-pre-restore-1-y.db"),
        None
    );
    assert_eq!(
        backup::safety_copy_timestamp_ms("bottie-pre-restore-1-not-a-uuid.sqlite3"),
        None
    );
}
