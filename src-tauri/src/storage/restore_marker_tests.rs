//! The recovery marker across a killed, finished or retried restore (#286, #287, #289).
//!
//! These drive `restore_from` through the fault seam, then relaunch with `initialize_for_app` and check what the
//! recovery screen would offer.

use std::fs;

use super::fault_seam::{Fault, with_faults};
use super::restore_fault_tests::{live_store_and_backup, titles};
use super::*;

/// Runs a restore that stops right after the live database changed, as a killed process would (#283), and
/// returns the safety copy's path.
fn kill_a_restore(live: &ConversationStore, backup: &std::path::Path) -> std::path::PathBuf {
    let safety = live.pre_restore_backup_path().expect("safety path");
    let killed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        with_faults(&[Fault::KillAfterLiveRestore], || {
            live.restore_from(backup, &safety)
        })
    }));
    assert!(killed.is_err(), "the restore should stop part-way");
    safety
}

#[test]
fn a_finished_restore_whose_marker_cannot_be_removed_relaunches_normally() {
    let (live, backup) = live_store_and_backup();
    let safety = live.pre_restore_backup_path().expect("safety path");

    with_faults(&[Fault::RemoveMarker], || {
        live.restore_from(&backup, &safety)
    })
    .expect("the restore itself succeeds");

    assert!(
        !live.recovery_pause_saved(),
        "the marker is settled, so no mismatch is reported"
    );
    let relaunched =
        ConversationStore::initialize_for_app(live.path.clone()).expect("startup should succeed");
    assert!(
        !relaunched.recovery_required,
        "#286: a paused healthy store would offer the safety copy, undoing the finished restore"
    );
    assert_eq!(titles(&relaunched.store), ["Backed up"]);
}

#[test]
fn a_finished_recovery_whose_marker_cannot_be_removed_relaunches_normally() {
    let (live, backup) = live_store_and_backup();
    kill_a_restore(&live, &backup);
    let relaunched = ConversationStore::initialize_for_app(live.path.clone())
        .expect("startup should succeed")
        .store;
    let preservation = relaunched
        .restore_preservation_path()
        .expect("damaged-data folder");

    with_faults(&[Fault::RemoveMarker], || {
        relaunched.restore_latest_automatic_backup(&preservation)
    })
    .expect("recovery from the safety copy succeeds");

    let again =
        ConversationStore::initialize_for_app(live.path.clone()).expect("startup should succeed");
    assert!(
        !again.recovery_required,
        "the copy recovery used must not be offered again as an undo"
    );
    assert_eq!(titles(&again.store), ["Live"]);
}

#[test]
fn a_killed_restore_whose_safety_copy_is_gone_says_so() {
    let (live, backup) = live_store_and_backup();
    let safety = kill_a_restore(&live, &backup);
    fs::remove_file(&safety).expect("safety copy should be removed");

    let relaunched =
        ConversationStore::initialize_for_app(live.path.clone()).expect("startup should succeed");
    let status = relaunched
        .store
        .recovery_status()
        .expect("status should read");

    assert_eq!(status.automatic_backup_count, 0);
    assert!(
        status.interrupted_restore_copy_unavailable,
        "#287: the screen must say the expected copy is not offered"
    );
    assert_eq!(
        serde_json::to_value(&status).expect("status should serialize")["interruptedRestoreCopyUnavailable"],
        true,
        "the frontend reads this key"
    );
    assert_eq!(
        relaunched.store.interrupted_restore_copy_warning(),
        Some("the pre-restore safety copy is missing".into())
    );
}

#[test]
fn a_restore_worker_killed_mid_restore_offers_the_safety_copy_without_a_relaunch() {
    // #289 (2): the command layer's unwind guard plus the marker, in one session.
    let (live, backup) = live_store_and_backup();
    let safety = live.pre_restore_backup_path().expect("safety path");
    let worker = live.clone();

    std::thread::spawn(move || {
        let _unwinding = worker.pause_if_unwinding(&safety);
        with_faults(&[Fault::KillAfterLiveRestore], || {
            worker.restore_from(&backup, &safety)
        })
    })
    .join()
    .expect_err("the worker should have panicked");

    assert!(live.is_recovery_required());
    let status = live.recovery_status().expect("status should read");
    assert_eq!(
        status.automatic_backup_count, 1,
        "the safety copy is offered"
    );
    assert!(!status.interrupted_restore_copy_unavailable);
}

#[test]
fn a_failed_recovery_from_the_safety_copy_keeps_it_for_a_retry() {
    // #289 (3): the marker's name must survive a failed recovery attempt.
    let (live, backup) = live_store_and_backup();
    kill_a_restore(&live, &backup);
    let relaunched = ConversationStore::initialize_for_app(live.path.clone())
        .expect("startup should succeed")
        .store;
    let preservation = relaunched
        .restore_preservation_path()
        .expect("damaged-data folder");

    with_faults(&[Fault::RecoveryInitialize], || {
        relaunched.restore_latest_automatic_backup(&preservation)
    })
    .expect_err("the first recovery fails");

    let status = relaunched.recovery_status().expect("status should read");
    assert_eq!(
        status.automatic_backup_count, 1,
        "the copy is still offered"
    );
    let preservation = relaunched
        .restore_preservation_path()
        .expect("damaged-data folder");
    relaunched
        .restore_latest_automatic_backup(&preservation)
        .expect("the retry should restore the safety copy");
    assert_eq!(
        titles(&relaunched),
        ["Live"],
        "the pre-restore data is back"
    );
}
