//! Failures of the restore, clean-up and preflight steps around a staged migration (#316): each
//! one must be logged, and a failed clean-up must not fail a start whose store is good.

use std::fs;

use super::{
    super::{
        CURRENT_SCHEMA_VERSION, ConversationStore,
        error::LOGGED_STEPS,
        migration_rollback::{
            MigrationFault, managed_recovery_points, migration_marker_path,
            rollback_failed_promotion,
        },
        migration_validation::source_snapshot,
        staging_sweep::tests::aged_file,
        tests::test_database_path,
    },
    conversation_exists, database_version, has_staging_copy, version_one_fixture,
};

/// What the user is told when the previous data could not be put back (#316).
const NOT_PUT_BACK: &str = "could not put your previous data back";

/// Starts the store at `path` and expects the start to fail with `migration_failed`.
fn failed_start(path: &std::path::Path, fault: MigrationFault) -> super::super::StorageError {
    let error = ConversationStore::initialize_with_migration_fault(path.to_path_buf(), fault)
        .expect_err("the start should fail");
    assert_eq!(error.code, "migration_failed");
    error
}

#[test]
fn a_rollback_that_cannot_restore_logs_both_attempts_and_warns_the_user() {
    let path = test_database_path();
    drop(version_one_fixture(&path, "unrestorable-source"));
    let snapshot = source_snapshot(&path).expect("source snapshot should read");
    let recovery = path.with_file_name("recovery.sqlite3");
    fs::write(&recovery, b"this recovery point is not a database").expect("recovery should write");
    let candidate = path.with_file_name("candidate.sqlite3");
    fs::write(&candidate, b"candidate").expect("candidate should write");
    LOGGED_STEPS.take();

    let error = rollback_failed_promotion(&path, &candidate, &recovery, 1, &snapshot)
        .expect_err("a recovery point that is not a database cannot be restored");

    // SQLite's online restore is tried first, then a copy-and-rename; the log names both causes.
    assert_eq!(
        LOGGED_STEPS.take(),
        ["promotion rollback: restore into the live file: \
          online restore: source: schema version: Error code 26: file is not a database; \
          replacement copy: source: schema version: Error code 26: file is not a database"]
    );
    assert!(error.message.contains(NOT_PUT_BACK), "{}", error.message);
    assert!(candidate.exists());
    // The half-made replacement is gone, and the live store was not touched.
    assert!(!has_staging_copy(&path));
    assert!(conversation_exists(&path, "unrestorable-source"));
}

/// SQLite would replay a leftover WAL into the database installed beside it (#279), so it goes
/// aside with the store it belongs to (#319).
#[test]
fn a_replaced_store_takes_its_wal_with_it() {
    let path = test_database_path();
    let recovery = path.with_file_name("recovery.sqlite3");
    drop(version_one_fixture(&path, "wal-source"));
    let snapshot = source_snapshot(&path).expect("source snapshot should read");
    fs::copy(&path, &recovery).expect("recovery point should copy");
    fs::write(&path, b"damaged during promotion").expect("live store should be damaged");
    // A folder where the WAL belongs can be moved, but not removed as a file.
    let wal = path.with_file_name(format!(
        "{}-wal",
        path.file_name()
            .expect("store should have a name")
            .display()
    ));
    let _ = fs::remove_file(&wal);
    fs::create_dir(&wal).expect("blocker should create");
    LOGGED_STEPS.take();

    rollback_failed_promotion(&path, &path.with_file_name("none"), &recovery, 1, &snapshot)
        .expect("the source should be put back");

    let logged = LOGGED_STEPS.take();
    assert_eq!(logged.len(), 2, "{logged:?}");
    assert!(
        logged[0].starts_with("cleanup: a displaced store file could not be removed: "),
        "{logged:?}"
    );
    // SQLite could not open that WAL, and the log says the fallback was used.
    assert_eq!(
        logged[1],
        "restore into the live file: online restore: copy: Error code 14: unable to open database file; \
         a replacement copy was installed instead"
    );
    assert!(!wal.is_dir());
    assert!(conversation_exists(&path, "wal-source"));
}

#[test]
fn a_candidate_that_cannot_be_removed_is_logged_but_does_not_fail_the_rollback() {
    let path = test_database_path();
    drop(version_one_fixture(&path, "leftover-source"));
    let snapshot = source_snapshot(&path).expect("source snapshot should read");
    let recovery = path.with_file_name("recovery.sqlite3");
    fs::copy(&path, &recovery).expect("recovery point should copy");
    // A folder where the candidate file belongs cannot be removed as a file.
    let candidate = path.with_file_name("candidate.sqlite3");
    fs::create_dir(&candidate).expect("blocker should create");
    LOGGED_STEPS.take();

    rollback_failed_promotion(&path, &candidate, &recovery, 1, &snapshot)
        .expect("the source is back in place");

    let logged = LOGGED_STEPS.take();
    assert_eq!(logged.len(), 1, "{logged:?}");
    // The cause's text differs between systems, but there must be one (#319).
    assert!(
        logged[0].starts_with("cleanup: a candidate file could not be removed: "),
        "{logged:?}"
    );
}

#[test]
fn candidates_left_by_earlier_failed_starts_are_removed_once_stale() {
    let path = test_database_path();
    drop(version_one_fixture(&path, "sweep-source"));
    let leftover = |name: &str, age_seconds: u64| {
        let file_path = path.with_file_name(name);
        aged_file(&file_path, std::time::Duration::from_secs(age_seconds));
        file_path
    };
    let id = uuid::Uuid::new_v4();
    let stale = leftover(&format!(".bottie-migration-candidate-{id}.sqlite3"), 7_200);
    let stale_wal = leftover(
        &format!(".bottie-migration-candidate-{id}.sqlite3-wal"),
        7_200,
    );
    let stale_replacement = leftover(
        &format!(".bottie-migration-replacement-{id}.sqlite3"),
        7_200,
    );
    let stale_marker = leftover(&format!(".bottie-migration-marker-{id}"), 7_200);
    // A displaced file can be the only copy of the previous store, and a young candidate can
    // belong to a start that is still running: both stay.
    let displaced = leftover(&format!(".bottie-migration-displaced-{id}.sqlite3"), 7_200);
    let young = leftover(
        &format!(
            ".bottie-migration-candidate-{}.sqlite3",
            uuid::Uuid::new_v4()
        ),
        60,
    );
    // Not a name Bottie writes, so not Bottie's to remove.
    let lookalike = leftover(".bottie-migration-candidate-notes.txt", 7_200);

    ConversationStore::initialize(path.clone()).expect("the upgrade should succeed");

    assert!(!stale.exists() && !stale_wal.exists() && !stale_replacement.exists());
    assert!(!stale_marker.exists());
    assert!(displaced.exists() && young.exists() && lookalike.exists());
    assert_eq!(database_version(&path), CURRENT_SCHEMA_VERSION);
}

#[test]
fn a_data_directory_that_cannot_be_created_logs_its_cause() {
    let blocker = test_database_path().with_file_name("not-a-directory");
    fs::write(&blocker, b"a file where the data directory belongs").expect("blocker should write");
    LOGGED_STEPS.take();

    failed_start(&blocker.join("bottie.sqlite3"), MigrationFault::None);

    let logged = LOGGED_STEPS.take();
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert!(logged[0].starts_with("data directory: "), "{logged:?}");
    assert!(!logged[0].contains("not-a-directory"), "{logged:?}");
}

/// Makes a directory read-only, or writable again, so removing or creating files in it fails.
#[cfg(unix)]
fn set_read_only(directory: &std::path::Path, read_only: bool) {
    use std::os::unix::fs::PermissionsExt;
    let mode = if read_only { 0o555 } else { 0o755 };
    fs::set_permissions(directory, fs::Permissions::from_mode(mode))
        .expect("directory permissions should change");
}

/// The store is migrated and valid, so an old recovery point that cannot be removed must not
/// fail the start: before #316 it did, once, with nothing in the log.
#[cfg(unix)]
#[test]
fn a_start_that_cannot_prune_old_recovery_points_succeeds_and_logs_it() {
    let path = test_database_path();
    drop(version_one_fixture(&path, "prune-source"));
    failed_start(&path, MigrationFault::AfterLivePromotion);
    let recovery_directory = path.with_file_name("migration-backups");
    // Two newer points of another schema make this upgrade's own point the third, which rotation
    // removes.
    for timestamp in [i64::MAX - 1, i64::MAX] {
        let name = format!(
            "bottie-migration-{timestamp}-{}-v7.sqlite3",
            uuid::Uuid::new_v4()
        );
        fs::write(recovery_directory.join(name), b"managed fixture").expect("point should write");
    }
    set_read_only(&recovery_directory, true);
    LOGGED_STEPS.take();

    let started = ConversationStore::initialize(path.clone());

    set_read_only(&recovery_directory, false);
    started.expect("a failed clean-up should not fail the start");
    assert_eq!(
        LOGGED_STEPS.take(),
        ["recovery point cleanup: remove: permission denied"]
    );
    assert!(!migration_marker_path(&path).exists());
    assert_eq!(
        managed_recovery_points(&path)
            .expect("recovery points should list")
            .len(),
        3
    );
}

/// A folder that takes no new files: the stale copy stays and the candidate cannot be made.
#[cfg(unix)]
#[test]
fn a_read_only_data_folder_logs_the_sweep_and_the_candidate_copy() {
    let path = test_database_path();
    // Held open, so the store's WAL files exist and it can still be read.
    let _source = version_one_fixture(&path, "read-only-source");
    let stale = path.with_file_name(format!(
        ".bottie-migration-candidate-{}.sqlite3",
        uuid::Uuid::new_v4()
    ));
    aged_file(&stale, std::time::Duration::from_secs(7_200));
    let data_directory = path.parent().expect("store should have a parent");
    set_read_only(data_directory, true);
    LOGGED_STEPS.take();

    let started = ConversationStore::initialize(path.clone());

    set_read_only(data_directory, false);
    assert_eq!(
        started.expect_err("the start should fail").code,
        "migration_failed"
    );
    assert_eq!(
        LOGGED_STEPS.take(),
        [
            "migration lock: permission denied; going on without it",
            "cleanup: 1 stale migration copies could not be checked or removed",
            "candidate copy: destination: Error code 14: unable to open database file"
        ]
    );
}

/// The live file is damaged and its folder is read-only, so neither the online restore nor the
/// copy-and-rename can put the source back.
#[cfg(unix)]
#[test]
fn a_restart_that_cannot_put_the_source_back_logs_why_and_warns_the_user() {
    let path = test_database_path();
    drop(version_one_fixture(&path, "stuck-rollback-source"));
    failed_start(&path, MigrationFault::AfterPromotionMarker);
    fs::write(&path, b"damaged during promotion").expect("live store should be damaged");
    let data_directory = path.parent().expect("store should have a parent");
    set_read_only(data_directory, true);
    LOGGED_STEPS.take();

    let error = ConversationStore::initialize(path.clone());

    set_read_only(data_directory, false);
    let error = error.expect_err("the start should fail");
    assert_eq!(error.code, "migration_failed");
    assert!(error.message.contains(NOT_PUT_BACK), "{}", error.message);
    let logged = LOGGED_STEPS.take();
    assert_eq!(logged.len(), 2, "{logged:?}");
    assert!(
        logged[0].starts_with("interrupted promotion: "),
        "{logged:?}"
    );
    assert!(
        logged[1].starts_with("startup rollback: restore into the live file: online restore: "),
        "{logged:?}"
    );
    assert!(logged[1].contains("; replacement copy: "), "{logged:?}");
    let folder = data_directory.display().to_string();
    assert!(
        logged.iter().all(|line| !line.contains(&folder)),
        "{logged:?}"
    );
    assert!(migration_marker_path(&path).exists());
    assert!(conversation_exists(
        &recovery_point(&path),
        "stuck-rollback-source"
    ));
}

/// The one recovery point an interrupted upgrade left.
#[cfg(unix)]
fn recovery_point(path: &std::path::Path) -> std::path::PathBuf {
    managed_recovery_points(path)
        .expect("recovery points should list")
        .pop()
        .expect("the recovery point should be kept")
}
