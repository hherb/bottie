//! Saving a backup over an earlier one: SQLite would replay the earlier file's leftover WAL or rollback journal into
//! the new backup (#323), and the earlier backup needs them when the new one cannot take its place (#327).

use std::{
    fs,
    path::{Path, PathBuf},
};

use super::{
    database_files::with_suffix,
    error::LOGGED_STEPS,
    fault_seam::{Fault, with_faults},
    restore_fault_tests::live_store_and_backup,
    tests::test_database_path,
};

/// Puts a WAL, a journal and an -shm file beside the backup at `earlier`.
fn add_sidecars(earlier: &Path) {
    for suffix in ["-wal", "-journal", "-shm"] {
        fs::write(with_suffix(earlier, suffix), suffix).expect("sidecar should be written");
    }
}

/// The contents of the WAL and the journal beside `database`.
fn sidecars(database: &Path) -> [Option<Vec<u8>>; 2] {
    ["-wal", "-journal"].map(|suffix| fs::read(with_suffix(database, suffix)).ok())
}

const KEPT: [Option<&[u8]>; 2] = [Some(b"-wal"), Some(b"-journal")];

/// The staging and moved-aside files a backup left beside `backup`.
fn hidden_files(backup: &Path) -> Vec<PathBuf> {
    fs::read_dir(backup.parent().expect("backup should have a folder"))
        .expect("folder should list")
        .map(|entry| entry.expect("entry should read").path())
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().contains("-backup-"))
        })
        .collect()
}

#[test]
fn a_new_backup_does_not_inherit_the_earlier_ones_sidecars() {
    let (live, earlier) = live_store_and_backup();
    add_sidecars(&earlier);

    live.backup_to(&earlier).expect("the backup should save");

    assert_eq!(sidecars(&earlier), [None, None]);
    assert!(!with_suffix(&earlier, "-shm").exists());
    assert_eq!(hidden_files(&earlier), Vec::<PathBuf>::new());
}

/// As when another program holds the WAL open on Windows.
#[test]
fn a_backup_that_cannot_move_a_sidecar_away_fails_and_keeps_the_earlier_one_whole() {
    let (live, earlier) = live_store_and_backup();
    add_sidecars(&earlier);
    let before = fs::read(&earlier).expect("earlier backup should read");

    let error = with_faults(&[Fault::MoveAside], || live.backup_to(&earlier))
        .expect_err("a backup beside a stale WAL must not count as saved");

    assert!(error.message.contains("moving an earlier"), "{error:?}");
    assert_eq!(
        fs::read(&earlier).expect("earlier backup should read"),
        before
    );
    assert_eq!(sidecars(&earlier).each_ref().map(Option::as_deref), KEPT);
    assert_eq!(hidden_files(&earlier), Vec::<PathBuf>::new());
}

#[test]
fn a_backup_that_cannot_take_its_place_returns_the_earlier_ones_sidecars() {
    let (live, _) = live_store_and_backup();
    let earlier = test_database_path();
    // A file cannot be renamed over a folder, which stands in for a backup that another program holds open.
    fs::create_dir(&earlier).expect("folder should be created");
    add_sidecars(&earlier);

    live.backup_to(&earlier)
        .expect_err("the backup should not take the folder's place");

    assert_eq!(sidecars(&earlier).each_ref().map(Option::as_deref), KEPT);
    assert_eq!(hidden_files(&earlier), Vec::<PathBuf>::new());
}

/// The commits in that WAL are then nowhere else, so it must stay and the message must say where it is.
#[test]
fn a_wal_that_cannot_be_put_back_is_kept_and_named() {
    let (live, _) = live_store_and_backup();
    let earlier = test_database_path();
    fs::create_dir(&earlier).expect("folder should be created");
    add_sidecars(&earlier);

    let error = with_faults(&[Fault::PutBack], || live.backup_to(&earlier))
        .expect_err("the backup should not take the folder's place");

    assert!(
        error.message.contains(".bottie-earlier-backup"),
        "{error:?}"
    );
    let [kept] = hidden_files(&earlier)
        .try_into()
        .expect("only the WAL should stay aside");
    assert!(kept.to_string_lossy().ends_with("-wal"));
    assert_eq!(fs::read(kept).expect("the WAL should be kept"), b"-wal");
}

/// The new backup is complete by then, so a leftover is only logged.
#[test]
fn an_earlier_sidecar_that_cannot_be_deleted_does_not_fail_the_backup() {
    let (live, earlier) = live_store_and_backup();
    // A folder cannot be removed as a file.
    fs::create_dir(with_suffix(&earlier, "-wal")).expect("folder should be created");
    LOGGED_STEPS.take();

    live.backup_to(&earlier).expect("the backup should save");

    assert!(!with_suffix(&earlier, "-wal").exists());
    let logged = LOGGED_STEPS.take();
    assert!(
        logged.first().is_some_and(
            |line| line.starts_with("backup: remove an earlier -wal, -shm or -journal file: ")
        ),
        "{logged:?}"
    );
}

/// SQLite rebuilds an -shm, so it does not go back with the others; one that then cannot be deleted stays beside
/// the backup, and only the log says so.
#[test]
fn an_shm_that_cannot_be_deleted_after_a_failed_backup_is_logged() {
    let (live, _) = live_store_and_backup();
    let earlier = test_database_path();
    fs::create_dir(&earlier).expect("folder should be created");
    add_sidecars(&earlier);
    LOGGED_STEPS.take();

    with_faults(&[Fault::RemoveChecked], || live.backup_to(&earlier))
        .expect_err("the backup should not take the folder's place");

    let logged = LOGGED_STEPS.take();
    assert!(
        logged.contains(&"backup: remove an earlier -shm file: other error".to_owned()),
        "{logged:?}"
    );
}

/// The restore deletes the previous files once it has committed, so that commit must be on disk by then, not only
/// handed to the operating system (#327). A power loss cannot be tested, so this pins the settings that make the
/// commit durable.
#[test]
fn the_connection_a_restore_writes_through_syncs_every_commit() {
    let (live, _) = live_store_and_backup();
    let connection = live.open_for_restore().expect("live store should open");
    let setting = |name: &str| -> i64 {
        connection
            .pragma_query_value(None, name, |row| row.get(0))
            .expect("setting should read")
    };

    assert_eq!(setting("synchronous"), 2, "FULL");
    assert_eq!(setting("fullfsync"), 1);
}
