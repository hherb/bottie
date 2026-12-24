//! The app starts through `initialize_for_app`, which checks the store before the staged preflight
//! and does more work after it. A failure there closes Bottie too, so it must be logged (#316).

use rusqlite::Connection;

use super::{
    super::{
        CURRENT_SCHEMA_VERSION, ConversationStore, error::LOGGED_STEPS, tests::test_database_path,
    },
    version_one_fixture,
};

/// Starts the app's store at `path` and returns the failure's code and what it logged.
fn failed_app_start(path: &std::path::Path) -> (&'static str, Vec<String>) {
    LOGGED_STEPS.take();
    let Err(error) = ConversationStore::initialize_for_app(path.to_path_buf()) else {
        panic!("the start should fail");
    };
    (error.code, LOGGED_STEPS.take())
}

#[test]
fn a_store_from_a_newer_bottie_logs_both_versions() {
    let path = test_database_path();
    let newer = CURRENT_SCHEMA_VERSION + 1;
    version_one_fixture(&path, "newer-source")
        .pragma_update(None, "user_version", newer)
        .expect("newer version should be set");

    assert_eq!(
        failed_app_start(&path),
        (
            "newer_schema",
            vec![format!(
                "store check: schema version {newer} is newer than this build's \
                 {CURRENT_SCHEMA_VERSION}"
            )]
        )
    );
}

/// The app's corruption check opens the store before the staged preflight does.
#[cfg(unix)]
#[test]
fn a_store_the_app_may_not_read_logs_what_sqlite_said() {
    use std::os::unix::fs::PermissionsExt;
    let path = test_database_path();
    drop(version_one_fixture(&path, "locked-source"));
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000))
        .expect("store should be locked");

    assert_eq!(
        failed_app_start(&path),
        (
            "internal",
            vec!["corruption check: Error code 14: unable to open database file".into()]
        )
    );
}

#[test]
fn a_step_after_the_preflight_logs_its_name_and_sqlites_cause() {
    for (table, step) in [
        ("provider_runs", "interrupted run recovery"),
        ("conversation_retention_policies", "retention"),
    ] {
        let path = test_database_path();
        drop(ConversationStore::initialize(path.clone()).expect("storage should initialize"));
        Connection::open(&path)
            .and_then(|connection| {
                connection.execute_batch(&format!("PRAGMA foreign_keys = OFF; DROP TABLE {table}"))
            })
            .expect("table should drop");

        assert_eq!(
            failed_app_start(&path),
            (
                "internal",
                vec![format!("{step}: internal: Error code 1: SQL logic error")]
            )
        );
    }
}
