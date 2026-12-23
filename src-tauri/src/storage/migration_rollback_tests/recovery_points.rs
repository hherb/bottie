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
