//! Which recovery points stay after a failed or finished update (#319). Each is a full copy of the
//! store, so repeated failures must not pile them up, nor push out an older schema's last one.

use std::{fs, path::PathBuf};

use super::{
    super::{
        ConversationStore,
        migration_rollback::{MigrationFault, managed_recovery_points},
        tests::test_database_path,
    },
    conversation_exists, version_one_fixture,
};

/// Runs one start that must fail through `fault`.
fn failed_start(path: &std::path::Path, fault: MigrationFault) {
    ConversationStore::initialize_with_migration_fault(path.to_path_buf(), fault)
        .expect_err("the start should fail");
}

/// Writes a recovery point as an earlier update from schema `version` would have named it.
fn earlier_point(store: &std::path::Path, created_at_ms: i64, version: i64) -> PathBuf {
    let directory = store.with_file_name("migration-backups");
    fs::create_dir_all(&directory).expect("recovery directory should create");
    let point = directory.join(format!(
        "bottie-migration-{created_at_ms}-{}-v{version}.sqlite3",
        uuid::Uuid::new_v4()
    ));
    fs::write(&point, b"managed fixture").expect("point should write");
    point
}

#[test]
fn an_update_that_keeps_failing_keeps_one_recovery_point_and_other_schemas_points() {
    let path = test_database_path();
    drop(version_one_fixture(&path, "failing-source"));
    let other_schema = [earlier_point(&path, 1, 7), earlier_point(&path, 2, 8)];

    for _ in 0..3 {
        failed_start(&path, MigrationFault::DuringLivePromotion);
    }

    let points = managed_recovery_points(&path).expect("recovery points should list");
    assert_eq!(points.len(), 3, "{points:?}");
    assert!(other_schema.iter().all(|point| points.contains(point)));
    // The newest is the one the last rollback restored from.
    assert!(conversation_exists(&points[0], "failing-source"));
}

#[test]
fn a_restart_that_rolls_back_removes_earlier_points_of_the_same_schema() {
    let path = test_database_path();
    drop(version_one_fixture(&path, "restart-source"));
    let earlier = earlier_point(&path, 1, 1);
    failed_start(&path, MigrationFault::AfterPromotionMarker);
    fs::write(&path, b"damaged during promotion").expect("live store should be damaged");

    failed_start(&path, MigrationFault::None);

    let points = managed_recovery_points(&path).expect("recovery points should list");
    assert_eq!(points.len(), 1, "{points:?}");
    assert!(!earlier.exists());
    assert!(conversation_exists(&points[0], "restart-source"));
}

#[test]
fn a_finished_update_does_not_let_failed_attempts_push_out_an_older_schemas_point() {
    let path = test_database_path();
    drop(version_one_fixture(&path, "finished-source"));
    let older_schema = earlier_point(&path, 1, 7);
    let failed_attempts = [earlier_point(&path, 2, 1), earlier_point(&path, 3, 1)];

    ConversationStore::initialize(path.clone()).expect("the update should succeed");

    assert!(older_schema.exists());
    assert!(failed_attempts.iter().all(|point| !point.exists()));
}

/// A restore migrates its copy of the backup in a folder of its own (#321), so however many run,
/// the live store's folder keeps the live store's own point and gains none.
#[test]
fn restoring_older_backups_leaves_the_live_stores_recovery_points_alone() {
    let path = test_database_path();
    drop(version_one_fixture(&path, "live-before-update"));
    let store = ConversationStore::initialize(path.clone()).expect("the update should succeed");
    let own = managed_recovery_points(&path).expect("recovery points should list");
    assert_eq!(own.len(), 1, "{own:?}");
    let backup = path.with_file_name("older-backup.sqlite3");
    drop(version_one_fixture(&backup, "in-older-backup"));

    // One more than the rotation keeps.
    for _ in 0..3 {
        let safety_copy = store
            .pre_restore_backup_path()
            .expect("safety copy should have a path");
        store
            .restore_from(&backup, &safety_copy)
            .expect("the backup should restore");
    }

    assert!(conversation_exists(&path, "in-older-backup"));
    assert_eq!(
        managed_recovery_points(&path).expect("recovery points should list"),
        own
    );
    assert!(conversation_exists(&own[0], "live-before-update"));
}

/// Bottie was killed after the promotion but before it removed the marker, so the next start
/// finishes the update. The failed attempt before it must not count in the rotation either.
#[test]
fn an_update_finished_on_restart_does_not_push_out_an_older_schemas_point() {
    let path = test_database_path();
    drop(version_one_fixture(&path, "restart-finish"));
    let older_schema = earlier_point(&path, 1, 7);
    failed_start(&path, MigrationFault::DuringLivePromotion);
    failed_start(&path, MigrationFault::AfterLivePromotion);

    ConversationStore::initialize(path.clone()).expect("the update should finish");

    assert!(older_schema.exists());
    let points = managed_recovery_points(&path).expect("recovery points should list");
    assert_eq!(points.len(), 2, "{points:?}");
}

/// The earlier points go only once the newer one has put the source back: until then one of them
/// may be the last good copy.
#[test]
fn a_rollback_that_fails_keeps_the_earlier_points() {
    let path = test_database_path();
    drop(version_one_fixture(&path, "failed-rollback"));
    let earlier = earlier_point(&path, 1, 1);

    failed_start(&path, MigrationFault::DuringPromotionRollback);

    assert!(earlier.exists());
}

#[test]
fn a_restart_whose_recovery_point_is_bad_keeps_the_earlier_points() {
    let path = test_database_path();
    drop(version_one_fixture(&path, "bad-point"));
    let earlier = earlier_point(&path, 1, 1);
    failed_start(&path, MigrationFault::AfterPromotionMarker);
    let marked = &managed_recovery_points(&path).expect("recovery points should list")[0];
    fs::write(marked, b"damaged recovery point").expect("recovery point should be damaged");
    fs::write(&path, b"damaged during promotion").expect("live store should be damaged");

    failed_start(&path, MigrationFault::None);

    assert!(earlier.exists());
}
