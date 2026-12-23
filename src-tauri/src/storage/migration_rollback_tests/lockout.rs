//! Starts that must not be locked out, overtaken by another process, or mistaken for a first
//! start (#319).

use std::fs;

use super::{
    super::{
        CURRENT_SCHEMA_VERSION, ConversationStore,
        error::LOGGED_STEPS,
        migration_rollback::{MigrationFault, managed_recovery_points, migration_marker_path},
        tests::test_database_path,
    },
    conversation_exists, database_version, has_staging_copy, version_one_fixture,
};

/// Bottie was killed right after it wrote the marker, so the live store is still the source. A
/// recovery point that then went bad must not keep the user out of an intact store.
#[test]
fn an_intact_source_is_updated_when_only_its_recovery_point_is_bad() {
    type Spoil = fn(&std::path::Path) -> std::io::Result<()>;
    let damage: Spoil = |point| fs::write(point, b"damaged recovery point");
    let delete: Spoil = |point| fs::remove_file(point);
    for spoil in [damage, delete] {
        let path = test_database_path();
        drop(version_one_fixture(&path, "locked-out-source"));
        ConversationStore::initialize_with_migration_fault(
            path.clone(),
            MigrationFault::AfterPromotionMarker,
        )
        .expect_err("marker fault should emulate process interruption");
        let point = managed_recovery_points(&path)
            .expect("recovery points should list")
            .pop()
            .expect("the interrupted update should leave a recovery point");
        spoil(&point).expect("recovery point should be spoiled");
        LOGGED_STEPS.take();

        ConversationStore::initialize(path.clone()).expect("the update should be retried");

        let logged = LOGGED_STEPS.take();
        assert_eq!(logged.len(), 3, "{logged:?}");
        assert!(
            logged[1].starts_with("recovery point check: "),
            "{logged:?}"
        );
        assert_eq!(
            logged[2],
            "interrupted promotion: the live store is still the intact source; retrying the update"
        );
        assert_eq!(database_version(&path), CURRENT_SCHEMA_VERSION);
        assert!(conversation_exists(&path, "locked-out-source"));
        assert!(!migration_marker_path(&path).exists());
        assert!(!has_staging_copy(&path));
    }
}

/// A second Bottie must not roll back or repeat a promotion that the first one has under way.
#[test]
fn a_start_waits_while_another_process_holds_the_migration_lock() {
    let path = test_database_path();
    drop(version_one_fixture(&path, "contended-source"));
    let other_process = fs::File::create(path.with_file_name(".bottie-migration.lock"))
        .expect("lock file should create");
    other_process.lock().expect("lock should be free");
    let (finished, wait_for_finish) = std::sync::mpsc::channel();
    let second = {
        let path = path.clone();
        std::thread::spawn(move || {
            let started = ConversationStore::initialize(path);
            finished.send(()).expect("test should still listen");
            (started, LOGGED_STEPS.take())
        })
    };

    // Long enough for the start to reach the lock on a busy machine. The logged line below, not
    // this time, is what proves that it waited.
    let while_locked = wait_for_finish.recv_timeout(std::time::Duration::from_millis(1_500));
    assert!(while_locked.is_err(), "the start did not wait for the lock");
    assert_eq!(database_version(&path), 1);

    drop(other_process);
    let (started, logged) = second.join().expect("second start should not panic");
    started.expect("the start should go on once the lock is free");
    assert_eq!(
        logged,
        ["migration lock: waiting for another Bottie to finish with the store"]
    );
    assert_eq!(database_version(&path), CURRENT_SCHEMA_VERSION);
}

/// A folder that cannot be searched hides the store and the marker. That is not a first start.
#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_searched_is_not_taken_for_an_empty_one() {
    use std::os::unix::fs::PermissionsExt;
    let path = test_database_path();
    drop(version_one_fixture(&path, "hidden-source"));
    let folder = path.parent().expect("store should have a parent");
    let set_mode = |mode| {
        fs::set_permissions(folder, fs::Permissions::from_mode(mode))
            .expect("folder permissions should change");
    };
    set_mode(0o000);
    LOGGED_STEPS.take();

    let started = ConversationStore::initialize_for_app(path.clone());

    set_mode(0o755);
    assert_eq!(
        started.err().expect("the start should fail").code,
        "migration_failed"
    );
    assert_eq!(
        LOGGED_STEPS.take(),
        ["promotion marker: check: permission denied"]
    );
    assert!(conversation_exists(&path, "hidden-source"));
}

/// Both checks of the store itself: the app's corruption check and the staged preflight's.
#[cfg(unix)]
#[test]
fn a_store_that_cannot_be_examined_is_not_taken_for_a_new_one() {
    let path = test_database_path();
    // A link to itself: the name exists, but following it fails.
    std::os::unix::fs::symlink(&path, &path).expect("link should create");
    LOGGED_STEPS.take();

    ConversationStore::initialize_for_app(path.clone())
        .err()
        .expect("the app's start should fail");
    ConversationStore::initialize(path.clone()).expect_err("the preflight should fail");

    let logged = LOGGED_STEPS.take();
    assert_eq!(logged.len(), 2, "{logged:?}");
    assert!(logged[0].starts_with("corruption check: "), "{logged:?}");
    assert!(
        logged[1].starts_with("store check: metadata: "),
        "{logged:?}"
    );
}
