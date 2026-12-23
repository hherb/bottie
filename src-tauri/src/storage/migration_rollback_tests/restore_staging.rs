//! A restore updates a private copy of the backup. Nothing of that update may reach the live
//! store's folder, or the next start would take it for an update of the live store (#321).

use std::{
    fs,
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
};

use super::{
    super::{
        ConversationStore,
        fault_seam::{Fault, with_faults},
        migration_rollback::{managed_recovery_points, migration_marker_path},
        tests::test_database_path,
    },
    conversation_exists, version_one_fixture,
};

/// Writes a backup from schema 1, so restoring it needs an update.
fn older_backup() -> PathBuf {
    let backup = test_database_path();
    drop(version_one_fixture(&backup, "in-older-backup"));
    backup
}

/// Restores `backup`, "killed" in the middle of updating its copy: nothing after that point runs.
fn killed_restore(store: &ConversationStore, backup: &std::path::Path) {
    let preserved = store
        .restore_preservation_path()
        .expect("preservation path should be chosen");
    let killed = catch_unwind(AssertUnwindSafe(|| {
        with_faults(&[Fault::KillStagingMigration], || {
            store.restore_from(backup, &preserved)
        })
    }));
    assert!(killed.is_err(), "the restore should stop part-way");
}

#[test]
fn a_recovery_killed_while_it_updates_the_backup_keeps_the_damaged_store() {
    let live = test_database_path();
    fs::write(&live, b"damaged live store").expect("live store should be damaged");
    let start = || {
        ConversationStore::initialize_for_app(live.clone())
            .expect("a damaged store should start in recovery")
    };
    let backup = older_backup();

    killed_restore(&start().store, &backup);
    let relaunched = start();

    assert!(relaunched.recovery_required);
    assert_eq!(
        fs::read(&live).expect("live store should read"),
        b"damaged live store"
    );
    let preserved = relaunched
        .store
        .restore_preservation_path()
        .expect("preservation path should be chosen");
    relaunched
        .store
        .restore_from(&backup, &preserved)
        .expect("a second try should recover");
    assert!(conversation_exists(&live, "in-older-backup"));
}

#[test]
fn a_restore_killed_while_it_updates_the_backup_leaves_no_trace_in_the_live_folder() {
    let live = test_database_path();
    let store = ConversationStore::initialize(live.clone()).expect("storage should initialize");

    killed_restore(&store, &older_backup());

    assert!(!migration_marker_path(&live).exists());
    assert_eq!(
        managed_recovery_points(&live).expect("recovery points should list"),
        Vec::<PathBuf>::new()
    );
}

/// A finished restore removes its staging folder, also when the backup was refused.
#[test]
fn a_restore_leaves_no_staging_behind() {
    let live = test_database_path();
    let store = ConversationStore::initialize(live.clone()).expect("storage should initialize");
    let backup = older_backup();
    let restore = || {
        let safety_copy = store
            .pre_restore_backup_path()
            .expect("safety copy should have a path");
        store.restore_from(&backup, &safety_copy)
    };
    let staging = || {
        fs::read_dir(live.parent().expect("store should have a folder"))
            .expect("store folder should list")
            .map(|entry| entry.expect("entry should read").file_name())
            .filter(|name| {
                name.to_string_lossy()
                    .starts_with(".bottie-restore-staging")
            })
            .collect::<Vec<_>>()
    };

    restore().expect("the backup should restore");
    assert_eq!(staging(), Vec::<std::ffi::OsString>::new());

    with_faults(&[Fault::WriteMarker], restore).expect_err("the restore should fail");
    assert_eq!(staging(), Vec::<std::ffi::OsString>::new());
}
