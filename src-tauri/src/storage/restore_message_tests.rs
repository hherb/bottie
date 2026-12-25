//! What a failed restore tells the user: it must not blame a good backup, or promise a safety copy that was never
//! made (#325).

use std::path::{Path, PathBuf};

use super::{
    StorageError,
    fault_seam::{Fault, with_faults},
    restore_cause_tests::damaged_store,
    restore_fault_tests::{live_store_and_backup, titles},
    restore_staging::staged_copy_failed,
    tests::{self, test_database_path},
};

const NOT_READ_BACK: &str = "Bottie could not start the restore (its copy of the backup could not be read back). \
                             Your current data was not changed.";

/// A backup that carries one attached file.
fn backup_with_a_file() -> PathBuf {
    let (source, _) = live_store_and_backup();
    let backup = test_database_path();
    let notes = backup.with_file_name("notes.txt");
    std::fs::write(&notes, b"attached notes").expect("attachment should be written");
    let ingested = source
        .ingest_attachment(&notes)
        .expect("attachment should ingest");
    tests::completed_ingestion(&source, ingested);
    let _ = source.backup_to(&backup).expect("backup should save");
    backup
}

/// Restores `backup` into a healthy store with `faults` armed, and checks that nothing live changed and that no
/// safety copy exists for a message to point at.
fn failed_before_the_safety_copy(backup: &Path, faults: &[Fault]) -> StorageError {
    let (live, _) = live_store_and_backup();
    let safety = live.pre_restore_backup_path().expect("safety path");

    let error = with_faults(faults, || live.restore_from(backup, &safety))
        .expect_err("the restore should fail");

    assert!(!safety.exists());
    assert_eq!(titles(&live), ["Live"]);
    error
}

#[test]
fn a_backup_that_cannot_be_copied_or_unpacked_is_not_called_invalid() {
    for fault in [Fault::CopyBackup, Fault::UnpackFiles] {
        let error = failed_before_the_safety_copy(&backup_with_a_file(), &[fault]);

        assert!(
            error
                .message
                .starts_with("Bottie could not start the restore ("),
            "{fault:?}: {error:?}"
        );
    }
}

/// The same steps run in a guided recovery, which makes no safety copy at all.
#[test]
fn a_recovery_that_cannot_copy_or_unpack_the_backup_says_nothing_changed() {
    for fault in [Fault::CopyBackup, Fault::UnpackFiles] {
        let store = damaged_store();
        let preserved = store.restore_preservation_path().expect("folder path");

        let error = with_faults(&[fault], || {
            store.restore_from(&backup_with_a_file(), &preserved)
        })
        .expect_err("the recovery should fail");

        assert!(
            error
                .message
                .starts_with("Bottie could not start the restore ("),
            "{fault:?}: {error:?}"
        );
        assert!(store.is_recovery_required());
        assert_eq!(
            std::fs::read(&store.path).expect("the damaged store should still be there"),
            b"damaged live store"
        );
        assert!(!preserved.exists());
    }
}

/// The backup passed its checks a moment before, so a restore and a recovery must both blame Bottie's copy of it.
#[test]
fn a_staged_copy_that_cannot_be_read_back_is_not_called_invalid() {
    let fault = [Fault::ReadStagedCopy];
    let error = failed_before_the_safety_copy(&backup_with_a_file(), &fault);
    assert_eq!(error.message, NOT_READ_BACK);

    let store = damaged_store();
    let preserved = store.restore_preservation_path().expect("folder path");
    let error = with_faults(&fault, || {
        store.restore_from(&backup_with_a_file(), &preserved)
    })
    .expect_err("the recovery should fail");
    assert_eq!(error.message, NOT_READ_BACK);
}

/// The backup itself passed this check a moment before, so its copy on Bottie's disk is at fault.
#[test]
fn a_staged_copy_that_fails_its_check_does_not_blame_the_backup() {
    let error =
        staged_copy_failed(StorageError::invalid_backup().because("quick_check: disk I/O error"));

    assert_eq!(error.message, NOT_READ_BACK);
    assert_eq!(
        error.log_text(),
        "internal: staged copy: invalid_request: quick_check: disk I/O error"
    );
    assert_eq!(
        staged_copy_failed(StorageError::restore()),
        StorageError::restore()
    );
}

/// A full disk and a backup that passes its checks but cannot be updated look the same here, so the message names both.
#[test]
fn a_backup_whose_copy_cannot_be_updated_is_not_simply_called_invalid() {
    let (source, backup) = live_store_and_backup();
    drop(source);
    // Schema 24 without a table its update needs: it passes every check a backup must pass before it is copied.
    rusqlite::Connection::open(&backup)
        .and_then(|connection| {
            connection.execute_batch(
                "DELETE FROM schema_migrations WHERE version > 24; PRAGMA user_version = 24;
                 DROP TABLE memory_chunks;",
            )
        })
        .expect("backup should be changed");

    let error = failed_before_the_safety_copy(&backup, &[]);

    assert_eq!(
        error.message,
        "Bottie could not start the restore (its copy of the backup could not be updated: the disk may be full, \
         or the backup damaged). Your current data was not changed."
    );
}
