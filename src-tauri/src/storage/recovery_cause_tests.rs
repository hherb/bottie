//! What the failure log says about guided recovery: why a start was paused, why a recovery point was passed over, and
//! why the recovery marker could not be written or removed (#326).

use std::{fs, path::PathBuf};

use super::{
    ConversationStore, StorageError,
    error::LOGGED_STEPS,
    fault_seam::{Fault, with_faults},
    recovery_marker::write_recovery_marker,
    restore_cause_tests::damaged_store,
    restore_fault_tests::live_store_and_backup,
    tests::test_database_path,
};

const NONE_FOUND: &str = "guided recovery: no usable recovery point was found";

/// Starts the app's store at `live` and returns what the start logged.
fn logged_by_start(live: PathBuf) -> Vec<String> {
    LOGGED_STEPS.take();
    let startup = ConversationStore::initialize_for_app(live).expect("the start should succeed");
    assert!(startup.recovery_required);
    LOGGED_STEPS.take()
}

/// Puts a file named like the automatic backup of `timestamp_ms` beside `store`.
fn add_automatic_backup(store: &ConversationStore, timestamp_ms: i64, contents: &[u8]) {
    let folder = store.path.with_file_name("automatic-backups");
    fs::create_dir_all(&folder).expect("backup folder should be created");
    fs::write(
        folder.join(format!(
            "bottie-auto-{timestamp_ms}-{}.sqlite3",
            uuid::Uuid::new_v4()
        )),
        contents,
    )
    .expect("automatic backup should be written");
}

#[test]
fn a_start_paused_by_a_damaged_store_logs_what_sqlite_said() {
    let live = test_database_path();
    fs::write(&live, b"damaged live store").expect("live store should be damaged");

    assert_eq!(
        logged_by_start(live),
        ["corruption check: Error code 26: file is not a database"]
    );
}

/// SQLite reports this damage as rows of `quick_check`, not as an error.
#[test]
fn a_start_paused_by_a_failed_quick_check_says_so() {
    let live = test_database_path();
    rusqlite::Connection::open(&live)
        .and_then(|connection| {
            // The index points at the schema's own page.
            connection.execute_batch(
                "CREATE TABLE notes (body TEXT); CREATE INDEX by_body ON notes (body);
                 PRAGMA writable_schema = ON;
                 UPDATE sqlite_schema SET rootpage = 1 WHERE name = 'by_body';",
            )
        })
        .expect("store should be damaged");

    assert_eq!(
        logged_by_start(live),
        ["corruption check: quick_check found damage"]
    );
}

/// The first paused start writes the marker. The log starts over at 64 KiB, so a later start must name the damage
/// again, or a user who stays paused for a while loses it (#331).
#[test]
fn every_start_paused_by_a_damaged_store_logs_what_sqlite_said() {
    let live = test_database_path();
    fs::write(&live, b"damaged live store").expect("live store should be damaged");
    logged_by_start(live.clone());

    assert_eq!(
        logged_by_start(live),
        [
            "recovery marker: an earlier session paused the store",
            "corruption check: Error code 26: file is not a database",
        ]
    );
}

#[test]
fn a_start_paused_by_a_marker_says_which_kind() {
    let (live, _) = live_store_and_backup();
    write_recovery_marker(&live.path, None).expect("marker should be written");
    assert_eq!(
        logged_by_start(live.path.clone()),
        ["recovery marker: an earlier session paused the store"]
    );

    let safety = live.pre_restore_backup_path().expect("safety path");
    write_recovery_marker(&live.path, Some(&safety)).expect("marker should be written");
    assert_eq!(
        logged_by_start(live.path.clone()),
        ["recovery marker: a restore did not finish, or could not be undone"]
    );
}

#[test]
fn a_recovery_logs_each_point_it_passes_over_but_a_status_query_logs_nothing() {
    let store = damaged_store();
    let (_, backup) = live_store_and_backup();
    add_automatic_backup(&store, 2_000, b"not a database");
    add_automatic_backup(
        &store,
        1_000,
        &fs::read(&backup).expect("backup should read"),
    );
    LOGGED_STEPS.take();

    let status = store.recovery_status().expect("status should read");
    assert_eq!(status.automatic_backup_count, 1);
    assert_eq!(LOGGED_STEPS.take(), Vec::<String>::new());

    let preserved = store.restore_preservation_path().expect("folder path");
    let restored = store
        .restore_latest_automatic_backup(&preserved)
        .expect("the older backup should be recovered");
    assert_eq!(restored, 1_000);
    assert_eq!(
        LOGGED_STEPS.take(),
        ["guided recovery: automatic backup of 2000 not used: \
          quick_check: Error code 26: file is not a database"]
    );
}

#[test]
fn a_recovery_with_no_usable_point_logs_why_each_failed() {
    let store = damaged_store();
    let safety = store.path.with_file_name(format!(
        "bottie-pre-restore-3000-{}.sqlite3",
        uuid::Uuid::new_v4()
    ));
    fs::write(&safety, b"not a database").expect("safety copy should be written");
    write_recovery_marker(&store.path, Some(&safety)).expect("marker should be written");
    add_automatic_backup(&store, 2_000, b"not a database");
    LOGGED_STEPS.take();

    let error = store
        .latest_recovery_point()
        .expect_err("no point should be usable");

    assert_eq!(error, StorageError::no_automatic_backup());
    assert_eq!(
        LOGGED_STEPS.take(),
        [
            "guided recovery: the pre-restore safety copy failed its check: \
             quick_check: Error code 26: file is not a database",
            "guided recovery: automatic backup of 2000 not used: \
             quick_check: Error code 26: file is not a database",
            NONE_FOUND,
        ]
    );
}

/// Nothing is passed over here, so without this line the log would not show that a recovery was tried at all.
#[test]
fn a_recovery_with_no_point_at_all_says_so() {
    let store = damaged_store();
    fs::create_dir(store.path.with_file_name("automatic-backups"))
        .expect("folder should be created");
    LOGGED_STEPS.take();

    let error = store
        .latest_recovery_point()
        .expect_err("there is no recovery point");

    assert_eq!(error, StorageError::no_automatic_backup());
    assert_eq!(LOGGED_STEPS.take(), [NONE_FOUND]);
}

#[test]
fn a_recovery_that_cannot_list_the_backup_folder_says_so() {
    let store = damaged_store();
    // A file cannot be listed as a folder.
    fs::write(store.path.with_file_name("automatic-backups"), b"").expect("file should be written");
    LOGGED_STEPS.take();

    store
        .latest_recovery_point()
        .expect_err("the backup folder cannot be listed");

    let logged = LOGGED_STEPS.take();
    let [not_listed, none_found] = logged.as_slice() else {
        panic!("{logged:?}");
    };
    assert!(
        not_listed.starts_with(
            "guided recovery: automatic backups not listed: internal: reading the backup folder: "
        ),
        "{logged:?}"
    );
    assert_eq!(none_found, NONE_FOUND);
}

/// A failing disk keeps the pause, so the log must show that the marker, not the store, was the reason: at a start,
/// and when a restore command asks whether the pause is saved.
#[test]
fn a_marker_that_cannot_be_read_is_logged_at_a_start_and_after_a_restore() {
    let unreadable = "recovery marker: the recovery marker could not be read: ";
    let (live, _) = live_store_and_backup();
    // A folder cannot be read as a file.
    fs::create_dir(live.path.with_file_name(".bottie-recovery-required"))
        .expect("folder should take the marker's place");

    let logged = logged_by_start(live.path.clone());
    assert!(
        logged
            .first()
            .is_some_and(|line| line.starts_with(unreadable)),
        "{logged:?}"
    );

    assert!(live.recovery_pause_saved());
    let logged = LOGGED_STEPS.take();
    assert!(
        matches!(logged.as_slice(), [line] if line.starts_with(unreadable)),
        "{logged:?}"
    );
}

#[test]
fn a_marker_that_cannot_be_written_or_cleared_logs_the_io_cause() {
    let (live, _) = live_store_and_backup();
    LOGGED_STEPS.take();

    with_faults(&[Fault::WriteMarker], || live.require_recovery());
    assert_eq!(LOGGED_STEPS.take(), ["recovery marker: write: other error"]);

    live.require_recovery();
    let faults = [
        Fault::RemoveMarker,
        Fault::ReplaceMarker,
        Fault::OverwriteMarker,
    ];
    let settled = with_faults(&faults, || live.settle_restore_pause(Ok(())));
    assert_eq!(settled, Ok(()));
    assert_eq!(
        LOGGED_STEPS.take(),
        [
            "recovery marker: remove: other error",
            "recovery marker: mark settled: other error",
            "recovery marker: mark settled in place: other error",
        ]
    );
}
