//! A failed restore or recovery logs why it failed, because its message to the user cannot say (#319).

use std::fs;

use super::{
    ConversationStore, StorageError,
    error::LOGGED_STEPS,
    fault_seam::{Fault, with_faults},
    recovery_marker::recovery_marker_exists,
    restore_fault_tests::{live_store_and_backup, titles},
    tests::test_database_path,
};

/// A store that started in recovery because its file is damaged.
pub(super) fn damaged_store() -> ConversationStore {
    let live = test_database_path();
    fs::write(&live, b"damaged live store").expect("live store should be damaged");
    ConversationStore::initialize_for_app(live)
        .expect("a damaged store should start in recovery")
        .store
}

/// Restores `backup` with `faults` armed; returns the failure and what it logged.
fn failed_restore(
    store: &ConversationStore,
    backup: &std::path::Path,
    faults: &[Fault],
) -> (StorageError, Vec<String>) {
    let preserved = store
        .restore_preservation_path()
        .expect("preservation path should be chosen");
    LOGGED_STEPS.take();
    let error = with_faults(faults, || store.restore_from(backup, &preserved))
        .expect_err("the restore should fail");
    (error, LOGGED_STEPS.take())
}

#[test]
fn a_refused_backup_logs_what_sqlite_said() {
    let (healthy, _) = live_store_and_backup();
    let unusable = test_database_path();
    fs::write(&unusable, b"not a database").expect("file should be written");

    for (store, step) in [(healthy, "restore"), (damaged_store(), "guided recovery")] {
        let (error, logged) = failed_restore(&store, &unusable, &[]);

        assert_eq!(error, StorageError::invalid_backup());
        assert_eq!(
            logged,
            [format!(
                "{step}: invalid_request: quick_check: Error code 26: file is not a database"
            )]
        );
    }
}

#[test]
fn a_recovery_that_cannot_install_or_put_back_logs_both_causes() {
    let (_, backup) = live_store_and_backup();

    let (error, logged) = failed_restore(
        &damaged_store(),
        &backup,
        &[Fault::InstallReplacement, Fault::PutBack],
    );

    assert_eq!(error, StorageError::recovery_rollback_failed());
    assert_eq!(
        logged,
        [
            "guided recovery: install: other error",
            "guided recovery: put back: other error",
            "guided recovery: internal",
        ]
    );
}

#[test]
fn a_recovery_that_cannot_open_or_remove_its_install_logs_both_causes() {
    let (_, backup) = live_store_and_backup();

    let (error, logged) = failed_restore(
        &damaged_store(),
        &backup,
        &[Fault::RecoveryInitialize, Fault::RemoveChecked],
    );

    assert_eq!(error, StorageError::recovery_leftovers());
    assert_eq!(
        logged,
        [
            "guided recovery: open the installed store: internal: injected failure",
            "guided recovery: remove the failed install: other error",
            "guided recovery: internal",
            "guided recovery: remove the staging folder: other error",
        ]
    );
}

#[test]
fn a_restore_that_fails_and_cannot_roll_back_logs_both_causes() {
    let (live, backup) = live_store_and_backup();

    let (error, logged) =
        failed_restore(&live, &backup, &[Fault::LiveRestore, Fault::LiveRollback]);

    assert_eq!(error, StorageError::restore_rollback_failed());
    assert_eq!(
        logged,
        [
            "restore: live store: injected failure",
            "restore: internal: rollback: injected failure",
        ]
    );
}

/// The damaged files must be moved into a folder first; one that cannot be created stops the recovery.
#[test]
fn a_recovery_that_cannot_preserve_the_damaged_files_logs_the_io_cause() {
    let (_, backup) = live_store_and_backup();
    let store = damaged_store();
    let taken = store.path.with_file_name("taken");
    fs::create_dir(&taken).expect("folder should be created");
    fs::write(taken.join("file"), b"in use").expect("file should be written");
    LOGGED_STEPS.take();

    let error = store
        .restore_from(&backup, &taken)
        .expect_err("an existing folder must not be reused");

    assert_eq!(error, StorageError::recovery_preservation());
    assert_eq!(
        LOGGED_STEPS.take(),
        ["guided recovery: internal: damaged-data folder: entity already exists"]
    );
}

/// Without a safety copy there is nothing to roll back to, so the restore must stop before it changes anything.
#[test]
fn a_restore_that_cannot_make_its_safety_copy_changes_nothing_and_logs_the_cause() {
    let (live, backup) = live_store_and_backup();
    let unwritable = live.path.with_file_name("missing").join("safety.sqlite3");
    LOGGED_STEPS.take();

    let error = live
        .restore_from(&backup, &unwritable)
        .expect_err("a restore without a safety copy must not start");

    assert_eq!(error, StorageError::restore_safety_copy());
    assert_eq!(
        LOGGED_STEPS.take(),
        ["restore: internal: safety copy: internal: Error code 14: unable to open database file"]
    );
    assert_eq!(titles(&live), ["Live"]);
    assert!(!live.is_recovery_required());
    assert!(!recovery_marker_exists(&live.path));
}

/// This failure's cause is not in its message, unlike that of a backup which cannot be written.
#[test]
fn a_restore_whose_live_store_cannot_be_opened_logs_what_sqlite_said() {
    let (live, backup) = live_store_and_backup();
    super::database_files::remove_database_files(&live.path);
    fs::create_dir(&live.path).expect("folder should take the store's place");

    let (error, logged) = failed_restore(&live, &backup, &[]);

    assert_eq!(error, StorageError::restore_safety_copy());
    assert_eq!(
        logged,
        ["restore: internal: safety copy: internal: Error code 14: unable to open database file"]
    );
}

/// Only `open_for_restore` syncs each commit (#327), so a restore must not write the live store through any other
/// connection: one that did would not be stopped here.
#[test]
fn a_restore_writes_the_live_store_through_the_syncing_connection() {
    let (live, backup) = live_store_and_backup();

    let (error, logged) = failed_restore(&live, &backup, &[Fault::OpenForRestore]);

    assert_eq!(error, StorageError::restore());
    assert_eq!(
        logged.first().map(String::as_str),
        Some("restore: open: internal: injected failure")
    );
    assert_eq!(titles(&live), ["Live"]);
}

/// A backup that carries attachments and generated images, unlike a bare copy of a store.
fn backup_with_files() -> std::path::PathBuf {
    let (source, _) = live_store_and_backup();
    let backup = test_database_path();
    let _ = source.backup_to(&backup).expect("backup should save");
    backup
}

/// Puts one file into each of the store's two file folders.
fn add_live_files(store: &ConversationStore) {
    for root in [store.attachment_root(), store.generated_asset_root()] {
        fs::create_dir_all(&root).expect("folder should be created");
        fs::write(root.join("kept.txt"), b"live").expect("live file should be written");
    }
}

fn has_live_files(store: &ConversationStore) -> [bool; 2] {
    [store.attachment_root(), store.generated_asset_root()]
        .map(|root| root.join("kept.txt").exists())
}

#[test]
fn a_restore_that_cannot_install_files_puts_the_previous_ones_back() {
    for fault in [Fault::InstallAttachments, Fault::InstallGeneratedAssets] {
        let (live, _) = live_store_and_backup();
        add_live_files(&live);

        let (error, logged) = failed_restore(&live, &backup_with_files(), &[fault]);

        assert_eq!(error, StorageError::restore());
        assert_eq!(
            logged,
            ["restore: install files: other error", "restore: internal"]
        );
        assert_eq!(has_live_files(&live), [true, true]);
        assert_eq!(titles(&live), ["Live"]);
    }
}

#[test]
fn a_restore_that_cannot_install_files_or_put_them_back_logs_every_cause_and_pauses() {
    let put_back = "restore: put files back: other error";
    for (fault, put_backs) in [
        (Fault::InstallAttachments, vec![put_back]),
        // The images' own put-back fails first, then that of the attachments installed before them.
        (Fault::InstallGeneratedAssets, vec![put_back, put_back]),
    ] {
        let (live, _) = live_store_and_backup();
        add_live_files(&live);

        let (error, logged) = failed_restore(&live, &backup_with_files(), &[fault, Fault::PutBack]);

        assert_eq!(error, StorageError::restore_rollback_failed());
        let expected = [
            vec!["restore: install files: other error"],
            put_backs,
            vec!["restore: internal"],
        ]
        .concat();
        assert_eq!(logged, expected);
        assert!(live.is_recovery_required());
    }
}

#[test]
fn a_recovery_that_cannot_install_files_puts_everything_back() {
    for (fault, operation) in [
        (Fault::InstallAttachments, "install attachments"),
        (Fault::InstallGeneratedAssets, "install generated images"),
    ] {
        let store = damaged_store();
        add_live_files(&store);

        let (error, logged) = failed_restore(&store, &backup_with_files(), &[fault]);

        assert_eq!(error, StorageError::recovery_failed());
        assert_eq!(
            logged,
            [
                format!("guided recovery: {operation}: other error"),
                "guided recovery: internal".to_owned()
            ]
        );
        assert_eq!(has_live_files(&store), [true, true]);
        assert_eq!(
            fs::read(&store.path).expect("the damaged file is put back"),
            b"damaged live store"
        );
        assert!(store.is_recovery_required());
    }
}

/// A journal left at the live path would be rolled back into the store that recovery installs there.
#[test]
fn a_recovery_moves_the_damaged_stores_rollback_journal_away_with_it() {
    let (_, backup) = live_store_and_backup();
    let store = damaged_store();
    let journal =
        |path: &std::path::Path| std::path::PathBuf::from(format!("{}-journal", path.display()));
    fs::write(journal(&store.path), b"damaged journal").expect("journal should be written");
    let preserved = store
        .restore_preservation_path()
        .expect("preservation path should be chosen");

    store
        .restore_from(&backup, &preserved)
        .expect("recovery should succeed");

    let file_name = store.path.file_name().expect("store should have a name");
    assert_eq!(
        fs::read(journal(&preserved.join(file_name))).expect("the journal should be preserved"),
        b"damaged journal"
    );
    assert_eq!(titles(&store), ["Backed up"]);
}

#[cfg(unix)]
#[test]
fn a_restore_that_cannot_create_its_staging_folder_says_it_did_not_start() {
    use std::os::unix::fs::PermissionsExt;

    let (live, backup) = live_store_and_backup();
    let folder = live.path.parent().expect("folder").to_path_buf();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).expect("folder should lock");
    if fs::write(folder.join("probe"), b"").is_ok() {
        // Root ignores directory permissions, so the folder cannot be made to fail.
        return;
    }

    let (error, logged) = failed_restore(&live, &backup, &[]);

    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).expect("folder should unlock");
    assert_eq!(
        error,
        StorageError::restore_not_started(std::io::ErrorKind::PermissionDenied)
    );
    assert_eq!(
        logged,
        ["restore: internal: staging folder: permission denied"]
    );
    assert!(!live.is_recovery_required());
    assert_eq!(titles(&live), ["Live"]);
}

/// The restore is over by then, so the count has nothing to say about the backup (#332).
#[test]
fn a_failed_count_of_missing_files_names_what_sqlite_said() {
    let connection = rusqlite::Connection::open_in_memory().expect("memory store should open");
    // The catalogue lacks the columns the count reads, so SQLite refuses the statement.
    connection
        .execute_batch("CREATE TABLE attachments (id TEXT)")
        .expect("table should be created");
    let root = std::path::Path::new("unused");

    let error = super::portable_backup::missing_content_count(&connection, root, root)
        .expect_err("the count should fail");

    assert_eq!(error, StorageError::internal());
    assert_eq!(error.log_text(), "internal: Error code 1: SQL logic error");
}
