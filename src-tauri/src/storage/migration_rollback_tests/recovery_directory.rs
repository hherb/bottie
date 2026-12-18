//! A recovery directory that cannot be created stops the upgrade without leaving the migrated
//! candidate behind, so each relaunch does not add another full copy of the store.

use std::fs;

use super::{
    super::{ConversationStore, tests::test_database_path},
    conversation_exists, database_version, has_candidate_file, version_one_fixture,
};

#[test]
fn recovery_directory_failure_removes_the_migrated_candidate() {
    let path = test_database_path();
    drop(version_one_fixture(&path, "recovery-directory-source"));
    // A file where the recovery directory belongs makes creating it fail.
    fs::write(path.with_file_name("migration-backups"), b"not a directory")
        .expect("blocker should write");

    let error = ConversationStore::initialize(path.clone())
        .expect_err("a missing recovery directory should stop startup");

    assert_eq!(error.code, "migration_failed");
    assert_eq!(database_version(&path), 1);
    assert!(conversation_exists(&path, "recovery-directory-source"));
    assert!(!has_candidate_file(&path));
}
