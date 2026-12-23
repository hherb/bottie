//! A restore updates a private copy of the backup. Nothing of that update may reach the live
//! store's folder, or the next start would take it for an update of the live store (#321).

use std::{
    fs,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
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

/// The staging folders beside the store at `live`.
fn staging_folders(live: &Path) -> Vec<PathBuf> {
    fs::read_dir(live.parent().expect("store should have a folder"))
        .expect("store folder should list")
        .map(|entry| entry.expect("entry should read").path())
        .filter(|path| {
            path.file_name().is_some_and(|name| {
                name.to_string_lossy()
                    .starts_with(".bottie-restore-staging")
            })
        })
        .collect()
}

/// Restores `backup`, "killed" in the middle of updating its copy: nothing after that point runs.
/// Returns the staging folder it leaves, which holds that update's promotion marker.
fn killed_restore(store: &ConversationStore, backup: &Path) -> PathBuf {
    let preserved = store
        .restore_preservation_path()
        .expect("preservation path should be chosen");
    let killed = catch_unwind(AssertUnwindSafe(|| {
        with_faults(&[Fault::KillStagingMigration], || {
            store.restore_from(backup, &preserved)
        })
    }));
    assert!(killed.is_err(), "the restore should stop part-way");
    let [folder] = staging_folders(&store.path)
        .try_into()
        .expect("the killed restore should leave one staging folder");
    assert!(migration_marker_path(&folder.join("store.sqlite3")).exists());
    folder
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

    let _ = killed_restore(&start().store, &backup);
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
fn a_restore_killed_while_it_updates_the_backup_leaves_only_staging_that_is_swept() {
    let live = test_database_path();
    let store = ConversationStore::initialize(live.clone()).expect("storage should initialize");

    let folder = killed_restore(&store, &older_backup());

    assert!(!migration_marker_path(&live).exists());
    assert_eq!(
        managed_recovery_points(&live).expect("recovery points should list"),
        Vec::<PathBuf>::new()
    );
    fs::File::open(&folder)
        .and_then(|folder| {
            folder.set_modified(SystemTime::now() - Duration::from_secs(2 * 60 * 60))
        })
        .expect("folder should be backdated");
    assert_eq!(store.sweep_interrupted_restore_staging().removed, 1);
    assert!(!folder.exists());
}

/// A finished restore removes its staging folder, also when the restore fails.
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

    let _ = restore().expect("the backup should restore");
    assert_eq!(staging_folders(&live), Vec::<PathBuf>::new());

    with_faults(&[Fault::WriteMarker], restore).expect_err("the restore should fail");
    assert_eq!(staging_folders(&live), Vec::<PathBuf>::new());
}

#[test]
fn a_recovery_leaves_no_staging_behind() {
    let live = test_database_path();
    fs::write(&live, b"damaged live store").expect("live store should be damaged");
    let store = ConversationStore::initialize_for_app(live.clone())
        .expect("a damaged store should start in recovery")
        .store;
    let backup = older_backup();
    let recover = || {
        let preserved = store
            .restore_preservation_path()
            .expect("preservation path should be chosen");
        store.restore_from(&backup, &preserved)
    };

    with_faults(&[Fault::InstallReplacement], recover).expect_err("the recovery should fail");
    assert_eq!(staging_folders(&live), Vec::<PathBuf>::new());

    let _ = recover().expect("the backup should be recovered");
    assert_eq!(staging_folders(&live), Vec::<PathBuf>::new());
}
