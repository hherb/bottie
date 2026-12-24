//! End-to-end restore and recovery failures driven through the test-only fault seam (#277, #279, #281).
//!
//! No real filesystem setup can make a rollback or a put-back rename fail from inside `restore_from`, so these
//! tests arm `fault_seam` faults and then assert what the user would see: the error, the pause, and what a
//! relaunch does.

use std::fs;

use super::fault_seam::{Fault, with_faults};
use super::recovery_marker::recovery_marker_exists;
use super::*;

/// A live store holding one conversation, plus a backup file holding a different one.
pub(super) fn live_store_and_backup() -> (ConversationStore, std::path::PathBuf) {
    let backup = tests::test_database_path();
    let source = ConversationStore::initialize(backup.clone()).expect("backup should initialize");
    source
        .create_conversation("Backed up")
        .expect("backup conversation should be created");
    drop(source);
    let live = ConversationStore::initialize(tests::test_database_path())
        .expect("live store should initialize");
    live.create_conversation("Live")
        .expect("live conversation should be created");
    (live, backup)
}

/// A store paused at startup because its database file is damaged, plus a valid backup.
fn corrupt_startup_and_backup() -> (ConversationStore, std::path::PathBuf) {
    let backup = tests::test_database_path();
    ConversationStore::initialize(backup.clone()).expect("backup should initialize");
    let live_path = tests::test_database_path();
    fs::write(&live_path, b"damaged live store").expect("live store should be corrupted");
    let startup = ConversationStore::initialize_for_app(live_path)
        .expect("corruption should become a recoverable startup state");
    assert!(startup.recovery_required);
    (startup.store, backup)
}

/// Lists conversation titles, or panics if access is paused.
pub(super) fn titles(store: &ConversationStore) -> Vec<String> {
    store
        .list_conversations()
        .expect("conversations should list")
        .into_iter()
        .map(|conversation| conversation.title)
        .collect()
}

#[test]
fn a_failed_rollback_inside_restore_from_pauses_the_store_and_the_pause_survives_a_relaunch() {
    let (live, backup) = live_store_and_backup();
    let safety = live.pre_restore_backup_path().expect("safety path");

    let error = with_faults(&[Fault::LiveRestore, Fault::LiveRollback], || {
        live.restore_from(&backup, &safety)
    })
    .expect_err("the restore and its rollback both fail");

    assert_eq!(error, StorageError::restore_rollback_failed());
    assert!(
        live.is_recovery_required(),
        "#274: nothing may build on half-restored data"
    );
    assert!(recovery_marker_exists(&live.path));
    let relaunched = ConversationStore::initialize_for_app(live.path.clone())
        .expect("a paused store should start in recovery");
    assert!(
        relaunched.recovery_required,
        "#277: a relaunch must not lift the pause"
    );
    let preservation = relaunched
        .store
        .restore_preservation_path()
        .expect("damaged-data folder");
    relaunched
        .store
        .restore_latest_automatic_backup(&preservation)
        .expect("#283: recovery should offer the safety copy the error points to");
    assert_eq!(titles(&relaunched.store), ["Live"]);
}

#[test]
fn a_failed_restore_whose_rollback_works_leaves_the_store_usable() {
    let (live, backup) = live_store_and_backup();
    let safety = live.pre_restore_backup_path().expect("safety path");

    let error = with_faults(&[Fault::LiveRestore], || {
        live.restore_from(&backup, &safety)
    })
    .expect_err("the restore fails");

    assert_eq!(error, StorageError::restore());
    assert!(!live.is_recovery_required());
    assert!(!recovery_marker_exists(&live.path));
    assert_eq!(titles(&live), ["Live"]);
}

#[test]
fn a_failed_recovery_put_back_stays_paused_across_a_relaunch_with_an_empty_live_path() {
    let (store, backup) = corrupt_startup_and_backup();
    let preservation = store
        .restore_preservation_path()
        .expect("damaged-data folder");

    let error = with_faults(&[Fault::RecoveryInitialize, Fault::PutBack], || {
        store.restore_from(&backup, &preservation)
    })
    .expect_err("the recovery and its put-back both fail");

    assert_eq!(error, StorageError::recovery_rollback_failed());
    assert!(store.is_recovery_required());
    assert!(
        !store.path.exists(),
        "the damaged files are stranded in their folder"
    );
    let relaunched = ConversationStore::initialize_for_app(store.path.clone())
        .expect("a paused store should start in recovery");
    assert!(
        relaunched.recovery_required,
        "#277: no fresh empty store at relaunch"
    );
    assert!(
        !store.path.exists(),
        "startup must not create an empty database"
    );
}

#[test]
fn a_recovery_that_cannot_remove_its_install_says_the_damaged_data_was_put_back() {
    let (store, backup) = corrupt_startup_and_backup();
    let preservation = store
        .restore_preservation_path()
        .expect("damaged-data folder");

    let error = with_faults(&[Fault::RecoveryInitialize, Fault::RemoveChecked], || {
        store.restore_from(&backup, &preservation)
    })
    .expect_err("the recovery fails and leaves part of its install behind");

    // Not `recovery_rollback_failed`: that names a damaged-data folder, which is now empty and removed (#279).
    assert_eq!(error, StorageError::recovery_leftovers(), "#279");
    assert!(!preservation.exists());
    assert_eq!(
        fs::read(&store.path).expect("the damaged file is still put back"),
        b"damaged live store"
    );
    assert!(store.is_recovery_required());
}

#[test]
fn a_clean_recovery_failure_puts_the_damaged_data_back_and_stays_paused() {
    let (store, backup) = corrupt_startup_and_backup();
    let preservation = store
        .restore_preservation_path()
        .expect("damaged-data folder");

    let error = with_faults(&[Fault::RecoveryInitialize], || {
        store.restore_from(&backup, &preservation)
    })
    .expect_err("the recovery fails");

    assert_eq!(error, StorageError::recovery_failed());
    assert_eq!(
        fs::read(&store.path).expect("the damaged file is put back"),
        b"damaged live store"
    );
    assert!(store.is_recovery_required());
    assert!(recovery_marker_exists(&store.path));
}

#[test]
fn a_failed_install_rename_puts_the_damaged_data_back() {
    let (store, backup) = corrupt_startup_and_backup();
    let preservation = store
        .restore_preservation_path()
        .expect("damaged-data folder");

    let error = with_faults(&[Fault::InstallReplacement], || {
        store.restore_from(&backup, &preservation)
    })
    .expect_err("the replacement cannot be installed");

    assert_eq!(error, StorageError::recovery_failed());
    assert_eq!(
        fs::read(&store.path).expect("the damaged file is put back"),
        b"damaged live store"
    );
    assert!(store.is_recovery_required());
}

#[test]
fn a_failed_install_rename_reports_a_failed_put_back() {
    let (store, backup) = corrupt_startup_and_backup();
    let preservation = store
        .restore_preservation_path()
        .expect("damaged-data folder");

    let error = with_faults(&[Fault::InstallReplacement, Fault::PutBack], || {
        store.restore_from(&backup, &preservation)
    })
    .expect_err("neither the replacement nor the damaged files can be installed");

    // #281: this put-back's result must reach the user, or an empty live path reads as "left as it was" (#276).
    assert_eq!(error, StorageError::recovery_rollback_failed());
    assert!(!store.path.exists());
    assert!(store.is_recovery_required());
}

/// A store paused at startup with a damaged database, whose newest automatic snapshot holds one attachment.
/// `keep_attachments` leaves the live attachments folder in place, with an extra `kept.txt` in it.
fn corrupt_startup_with_attachment_snapshot(
    keep_attachments: bool,
) -> (ConversationStore, std::path::PathBuf) {
    let live_path = tests::test_database_path();
    let store =
        ConversationStore::initialize(live_path.clone()).expect("storage should initialize");
    let source = live_path.with_file_name("notes.txt");
    fs::write(&source, b"snapshot attachment").expect("attachment source should be written");
    tests::completed_ingestion(
        &store,
        store
            .ingest_attachment(&source)
            .expect("attachment should ingest"),
    );
    store
        .rotate_automatic_backups_at(86_400_000)
        .expect("automatic backup should be created");
    let attachments = store.attachment_root();
    drop(store);
    if keep_attachments {
        fs::write(attachments.join("kept.txt"), b"live bytes")
            .expect("live file should be written");
    } else {
        fs::remove_dir_all(&attachments).expect("live attachments should be removed");
    }
    database_files::remove_database_files(&live_path);
    fs::write(&live_path, b"damaged live store").expect("live store should be corrupted");
    let startup = ConversationStore::initialize_for_app(live_path)
        .expect("corruption should become a recoverable startup state");
    (startup.store, attachments)
}

#[test]
fn a_failed_recovery_removes_the_attachments_it_installed() {
    for keep_attachments in [false, true] {
        let (store, attachments) = corrupt_startup_with_attachment_snapshot(keep_attachments);
        let preservation = store
            .restore_preservation_path()
            .expect("damaged-data folder");

        let error = with_faults(&[Fault::RecoveryInitialize], || {
            store.restore_latest_automatic_backup(&preservation)
        })
        .expect_err("the recovery fails after installing the snapshot's attachments");

        assert_eq!(error, StorageError::recovery_failed());
        if keep_attachments {
            // The live folder comes back as it was, without the snapshot's files mixed in (#279).
            let entries: Vec<_> = fs::read_dir(&attachments)
                .expect("the live attachments folder is put back")
                .map(|entry| entry.expect("entry").file_name())
                .collect();
            assert!(entries.contains(&"kept.txt".into()));
        } else {
            assert!(
                !attachments.exists(),
                "#279: the snapshot's attachments must not stay"
            );
        }
    }
}

#[test]
fn a_successful_recovery_removes_the_marker_so_the_next_launch_is_normal() {
    let (store, backup) = corrupt_startup_and_backup();
    let preservation = store
        .restore_preservation_path()
        .expect("damaged-data folder");

    store
        .restore_from(&backup, &preservation)
        .expect("recovery should succeed");

    assert!(!store.is_recovery_required());
    assert!(!recovery_marker_exists(&store.path));
    let relaunched = ConversationStore::initialize_for_app(store.path.clone())
        .expect("the recovered store should start");
    assert!(!relaunched.recovery_required);
}

#[test]
fn a_marker_pauses_a_healthy_database_at_startup() {
    // The half-restored case (#274): SQLite reads the file as healthy, but its contents are unknown.
    let path = tests::test_database_path();
    ConversationStore::initialize(path.clone()).expect("storage should initialize");
    recovery_marker::write_recovery_marker(&path, None).expect("marker should be written");

    let startup = ConversationStore::initialize_for_app(path).expect("startup should succeed");

    assert!(startup.recovery_required);
    assert_eq!(
        startup
            .store
            .list_conversations()
            .expect_err("conversation access must remain paused")
            .code,
        "recovery_required"
    );
}

#[cfg(unix)]
#[test]
fn checked_folder_removal_reports_a_folder_it_could_not_remove() {
    use std::os::unix::fs::PermissionsExt;

    let root = tests::test_database_path().with_file_name("attachments");
    let locked = root.join("locked");
    fs::create_dir_all(&locked).expect("folder should be created");
    fs::write(locked.join("file"), b"backup bytes").expect("file should be written");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).expect("folder should lock");

    let removed = database_files::remove_dir_checked(&root);

    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).expect("folder should unlock");
    assert!(
        removed.is_err(),
        "a leftover root must not read as removed (#279)"
    );
    assert!(database_files::remove_dir_checked(&root).is_ok());
    assert!(
        database_files::remove_dir_checked(&root).is_ok(),
        "a folder already gone counts as removed"
    );
}

#[cfg(unix)]
#[test]
fn checked_database_removal_reports_a_sidecar_it_could_not_remove() {
    let live = tests::test_database_path();
    let wal = live.with_file_name(format!(
        "{}-wal",
        live.file_name().expect("name").to_string_lossy()
    ));
    // A folder where the WAL should be cannot be removed as a file, like a locked leftover WAL (#279).
    fs::create_dir(&wal).expect("folder should be created");
    fs::write(&live, b"database").expect("database should be written");

    assert!(database_files::remove_database_files_checked(&live).is_err());
    assert!(!live.exists(), "the rest of the bundle is still removed");
    fs::remove_dir(&wal).expect("folder should be removed");
    assert!(database_files::remove_database_files_checked(&live).is_ok());
}

/// SQLite would replay the earlier backup's leftover WAL or rollback journal into the new backup (#323).
#[test]
fn a_backup_beside_a_stale_sidecar_removes_it_or_fails_and_keeps_the_earlier_file() {
    let (live, earlier) = live_store_and_backup();
    for suffix in ["-shm", "-journal", "-wal"] {
        let before = fs::read(&earlier).expect("earlier backup should read");
        let stale = std::path::PathBuf::from(format!("{}{suffix}", earlier.display()));
        // A folder in its place cannot be removed as a file, like a file another program holds open.
        fs::create_dir(&stale).expect("folder should be created");

        let error = live
            .backup_to(&earlier)
            .expect_err("a backup beside a stale sidecar must not count as saved");

        assert!(error.message.contains("-journal file"), "{error:?}");
        assert_eq!(
            fs::read(&earlier).expect("earlier backup should read"),
            before
        );
        fs::remove_dir(&stale).expect("folder should be removed");
        fs::write(&stale, b"stale").expect("stale file should be written");
        live.backup_to(&earlier).expect("the retry should save");
        assert!(!stale.exists(), "{suffix} would replay into the new backup");
    }
}

#[cfg(unix)]
#[test]
fn a_pause_that_cannot_be_saved_still_pauses_and_reads_as_unsaved() {
    use std::os::unix::fs::PermissionsExt;

    let store = ConversationStore::initialize(tests::test_database_path())
        .expect("storage should initialize");
    let folder = store.path.parent().expect("folder").to_path_buf();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).expect("folder should lock");

    store.require_recovery();

    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).expect("folder should unlock");
    assert!(
        store.is_recovery_required(),
        "#274: the in-memory pause holds"
    );
    assert!(
        !store.recovery_pause_saved(),
        "#277: the restore commands warn from this mismatch"
    );
}

#[test]
fn a_restore_killed_after_changing_the_live_store_relaunches_into_recovery_with_the_safety_copy() {
    let (live, backup) = live_store_and_backup();
    let safety = live.pre_restore_backup_path().expect("safety path");

    // A panic with no unwind guard at this layer stands in for a kill: nothing after it runs (#283).
    let killed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        with_faults(&[Fault::KillAfterLiveRestore], || {
            live.restore_from(&backup, &safety)
        })
    }));
    assert!(killed.is_err(), "the restore should stop part-way");
    assert_eq!(
        titles(&live),
        ["Backed up"],
        "the live store is half-restored"
    );

    let relaunched = ConversationStore::initialize_for_app(live.path.clone())
        .expect("a half-restored store should start in recovery");
    assert!(
        relaunched.recovery_required,
        "#283: it must not open as healthy"
    );
    let status = relaunched
        .store
        .recovery_status()
        .expect("status should read");
    assert_eq!(
        status.automatic_backup_count, 1,
        "the safety copy is offered"
    );
    let preservation = relaunched
        .store
        .restore_preservation_path()
        .expect("damaged-data folder");
    relaunched
        .store
        .restore_latest_automatic_backup(&preservation)
        .expect("the safety copy should restore");
    assert_eq!(
        titles(&relaunched.store),
        ["Live"],
        "the pre-restore data is back"
    );
    assert!(!recovery_marker_exists(&live.path));
}

#[test]
fn a_restore_that_completes_leaves_no_marker() {
    let (live, backup) = live_store_and_backup();
    let safety = live.pre_restore_backup_path().expect("safety path");

    live.restore_from(&backup, &safety)
        .expect("restore should succeed");

    assert_eq!(titles(&live), ["Backed up"]);
    assert!(!recovery_marker_exists(&live.path));
}

#[test]
fn a_restore_that_cannot_save_its_marker_changes_nothing() {
    let (live, backup) = live_store_and_backup();
    let safety = live.pre_restore_backup_path().expect("safety path");

    let error = with_faults(&[Fault::WriteMarker], || {
        live.restore_from(&backup, &safety)
    })
    .expect_err("an unguarded restore must not start");

    // #287: the message says nothing changed and names the cause, unlike a restore that rolled back.
    assert_eq!(
        error,
        StorageError::restore_not_started(std::io::ErrorKind::Other)
    );
    assert!(error.message.contains("other error"), "{}", error.message);
    assert!(!live.is_recovery_required());
    assert!(!recovery_marker_exists(&live.path));
    assert_eq!(titles(&live), ["Live"]);
}
