//! The user only ever sees `migration_failed`, so each staged-migration failure must log which
//! step failed and a path-free cause (#310, #314). These tests pin the logged lines.

use std::fs;

use super::{
    super::{
        ConversationStore,
        error::LOGGED_STEPS,
        migration_rollback::{MigrationFault, migration_marker_path, rollback_failed_promotion},
        migration_validation::source_snapshot,
        tests::test_database_path,
    },
    conversation_exists, database_version, has_candidate_file, version_one_fixture,
};

const NOT_A_DATABASE: &str = "Error code 26: file is not a database";

/// Takes the "step: cause" lines `migration_step` logged on this thread so far.
fn logged() -> Vec<String> {
    LOGGED_STEPS.take()
}

/// Starts a version-one store through `fault` and returns what the failed start logged.
fn failed_start(path: &std::path::Path, fault: MigrationFault) -> Vec<String> {
    let error = ConversationStore::initialize_with_migration_fault(path.to_path_buf(), fault)
        .expect_err("the start should fail");
    assert_eq!(error.code, "migration_failed");
    logged()
}

#[test]
fn an_unreadable_store_logs_what_sqlite_said() {
    let path = test_database_path();
    fs::write(&path, b"this is not a SQLite database file").expect("damaged store should write");

    assert_eq!(
        failed_start(&path, MigrationFault::None),
        [format!("store check: schema version: {NOT_A_DATABASE}")]
    );
}

#[test]
fn a_store_that_fails_its_check_logs_the_check() {
    let ledger_path = test_database_path();
    version_one_fixture(&ledger_path, "ledger-source")
        .execute("DELETE FROM schema_migrations", [])
        .expect("ledger should be malformed");
    assert_eq!(
        failed_start(&ledger_path, MigrationFault::None),
        ["store check: migration ledger differs"]
    );

    // Tables but no schema version: not an empty file, and not a store this build wrote.
    let unversioned_path = test_database_path();
    version_one_fixture(&unversioned_path, "unversioned-source")
        .pragma_update(None, "user_version", 0)
        .expect("version should reset");
    assert_eq!(
        failed_start(&unversioned_path, MigrationFault::None),
        ["store check: schema version 0 is not a Bottie store"]
    );
}

#[test]
fn a_failed_promotion_logs_its_cause_and_removes_the_candidate() {
    let path = test_database_path();
    drop(version_one_fixture(&path, "promotion-source"));

    assert_eq!(
        failed_start(&path, MigrationFault::DuringLivePromotion),
        ["live promotion: injected fault"]
    );
    assert!(!has_candidate_file(&path));
    assert!(!migration_marker_path(&path).exists());
}

#[test]
fn a_failed_rollback_keeps_the_marker_and_candidate_for_the_next_start() {
    let path = test_database_path();
    drop(version_one_fixture(&path, "rollback-source"));
    let snapshot = source_snapshot(&path).expect("source snapshot should read");
    let recovery = path.with_file_name("recovery.sqlite3");
    fs::copy(&path, &recovery).expect("recovery point should copy");
    let candidate = path.with_file_name("candidate.sqlite3");
    fs::write(&candidate, b"candidate").expect("candidate should write");
    fs::write(migration_marker_path(&path), b"marker").expect("marker should write");

    // The recovery point is version 1, so a put-back that expects version 2 fails its check.
    rollback_failed_promotion(&path, &candidate, &recovery, 2, &snapshot)
        .expect_err("a put-back that fails its check should fail");

    assert_eq!(
        logged(),
        ["promotion rollback: schema version 1, expected 2"]
    );
    assert!(candidate.exists());
    assert!(migration_marker_path(&path).exists());
}

#[test]
fn a_restart_after_an_interrupted_promotion_logs_what_it_found() {
    let path = test_database_path();
    drop(version_one_fixture(&path, "interrupted-source"));
    failed_start(&path, MigrationFault::AfterPromotionMarker);
    fs::write(&path, b"damaged during promotion").expect("live store should be damaged");

    // The source comes back from the recovery point, and the log says why the start still failed.
    assert_eq!(
        failed_start(&path, MigrationFault::None),
        [format!(
            "interrupted promotion: quick_check: {NOT_A_DATABASE}"
        )]
    );
    assert_eq!(database_version(&path), 1);
    assert!(conversation_exists(&path, "interrupted-source"));
    assert!(!migration_marker_path(&path).exists());
}

#[test]
fn a_restart_that_cannot_roll_back_logs_why_and_keeps_the_marker() {
    let path = test_database_path();
    drop(version_one_fixture(&path, "stuck-source"));
    failed_start(&path, MigrationFault::AfterPromotionMarker);
    fs::write(&path, b"damaged during promotion").expect("live store should be damaged");
    let recovery_directory = path.with_file_name("migration-backups");
    for entry in fs::read_dir(&recovery_directory).expect("recovery directory should list") {
        fs::write(
            entry.expect("entry should read").path(),
            b"damaged recovery point",
        )
        .expect("recovery point should be damaged");
    }

    assert_eq!(
        failed_start(&path, MigrationFault::None),
        [format!(
            "recovery point check: quick_check: {NOT_A_DATABASE}"
        )]
    );
    assert!(migration_marker_path(&path).exists());
}
