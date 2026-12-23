//! A failed restore or recovery logs why it failed, because its message to the user cannot say (#319).

use std::fs;

use super::{
    ConversationStore, StorageError,
    error::LOGGED_STEPS,
    fault_seam::{Fault, with_faults},
    restore_fault_tests::live_store_and_backup,
    tests::test_database_path,
};

/// A store that started in recovery because its file is damaged.
fn damaged_store() -> ConversationStore {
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
