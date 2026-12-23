//! The user only ever sees `migration_failed`, so each staged-migration failure must log which
//! step failed and a path-free cause (#310, #314). These tests pin the logged lines.

use std::{
    fs,
    io::{Seek, SeekFrom, Write},
};

use super::{
    super::{
        CURRENT_SCHEMA_VERSION, ConversationStore,
        error::LOGGED_STEPS,
        migration_rollback::{MigrationFault, migration_marker_path, rollback_failed_promotion},
        migration_validation::source_snapshot,
        tests::test_database_path,
    },
    conversation_exists, database_version, has_staging_copy, version_one_fixture,
};

const NOT_A_DATABASE: &str = "Error code 26: file is not a database";

/// Takes the "step: cause" lines `migration_step` logged on this thread so far.
fn logged() -> Vec<String> {
    LOGGED_STEPS.take()
}

/// What the user is told when the update left the conversations as they were.
const KEPT: &str = "Any existing conversations were kept.";
/// What the user is told when the previous data could not be put back (#316).
const NOT_PUT_BACK: &str = "could not put your previous data back";
/// What the user is told when an unfinished update can be neither finished nor undone.
const UNFINISHED: &str = "could not safely finish or undo it";

/// Starts a version-one store through `fault` and returns what the failed start logged.
fn failed_start(path: &std::path::Path, fault: MigrationFault) -> Vec<String> {
    failed_start_saying(path, fault, KEPT)
}

/// Like `failed_start`, for a start whose message to the user must contain `message`.
fn failed_start_saying(
    path: &std::path::Path,
    fault: MigrationFault,
    message: &str,
) -> Vec<String> {
    let error = ConversationStore::initialize_with_migration_fault(path.to_path_buf(), fault)
        .expect_err("the start should fail");
    assert_eq!(error.code, "migration_failed");
    assert!(error.message.contains(message), "{}", error.message);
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
        ["store check: migration ledger row count is 0, expected 1"]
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
    assert!(!has_staging_copy(&path));
    assert!(!migration_marker_path(&path).exists());
}

#[test]
fn a_promotion_whose_rollback_fails_logs_both_and_warns_the_user() {
    let path = test_database_path();
    drop(version_one_fixture(&path, "unrecoverable-source"));

    let logged = failed_start_saying(&path, MigrationFault::DuringPromotionRollback, NOT_PUT_BACK);

    assert_eq!(logged.len(), 2, "{logged:?}");
    assert_eq!(logged[0], "live promotion: injected fault");
    assert!(logged[1].starts_with("promotion rollback: "), "{logged:?}");
    assert!(migration_marker_path(&path).exists());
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
        [
            format!("interrupted promotion: quick_check: {NOT_A_DATABASE}"),
            // SQLite could not restore into the damaged file, so a copy replaced it (#319).
            format!(
                "restore into the live file: online restore: copy: {NOT_A_DATABASE}; \
                 a replacement copy was installed instead"
            ),
        ]
    );
    assert_eq!(database_version(&path), 1);
    assert!(conversation_exists(&path, "interrupted-source"));
    assert!(!migration_marker_path(&path).exists());
    // The damaged file went aside and the replacement took its place; neither copy may stay.
    assert!(!has_staging_copy(&path));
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

    // The recovery point is the copy that failed, so the message must not offer it.
    assert_eq!(
        failed_start_saying(&path, MigrationFault::None, UNFINISHED),
        [
            format!("interrupted promotion: quick_check: {NOT_A_DATABASE}"),
            format!("recovery point check: quick_check: {NOT_A_DATABASE}"),
            // Nor is the live store a source that could simply be updated again (#319).
            format!(
                "interrupted promotion: the live store is not the intact source: \
                 quick_check: {NOT_A_DATABASE}"
            ),
        ]
    );
    assert!(migration_marker_path(&path).exists());
}

/// Rewrites one field of the promotion marker an interrupted start left behind.
fn set_marker_field(path: &std::path::Path, field: &str, value: serde_json::Value) {
    let marker_path = migration_marker_path(path);
    let mut marker: serde_json::Value =
        serde_json::from_slice(&fs::read(&marker_path).expect("marker should read"))
            .expect("marker should parse");
    marker[field] = value;
    fs::write(&marker_path, marker.to_string()).expect("marker should rewrite");
}

#[test]
fn a_marker_that_cannot_be_read_logs_why() {
    for (bytes, line) in [
        (b"marker".to_vec(), "promotion marker: parse: Syntax"),
        // `deny_unknown_fields`: a marker with a field this build does not know is refused.
        (
            br#"{"unexpected":"field"}"#.to_vec(),
            "promotion marker: parse: Data",
        ),
        (
            vec![b' '; 4_097],
            "promotion marker: read: larger than 4096 bytes",
        ),
    ] {
        let path = test_database_path();
        drop(version_one_fixture(&path, "marker-source"));
        fs::write(migration_marker_path(&path), bytes).expect("marker should write");

        assert_eq!(
            failed_start_saying(&path, MigrationFault::None, UNFINISHED),
            [line]
        );
    }
}

#[test]
fn a_marker_that_breaks_its_contract_logs_the_broken_rule() {
    for (field, value, line) in [
        (
            "phase",
            serde_json::Value::from("done"),
            "promotion marker: phase is not prepared",
        ),
        (
            "targetVersion",
            (CURRENT_SCHEMA_VERSION + 1).into(),
            "promotion marker: target version is newer than this build",
        ),
        (
            "sourceVersion",
            0.into(),
            "promotion marker: source version is out of range",
        ),
        (
            "candidateFile",
            "../candidate.sqlite3".into(),
            "promotion marker: a file name is not a plain leaf",
        ),
        (
            "operationId",
            "not-a-uuid".into(),
            "promotion marker: operation id is not a UUID",
        ),
        (
            "operationId",
            uuid::Uuid::nil().to_string().into(),
            "promotion marker: candidate name does not match the operation",
        ),
        // Another operation's recovery point holds other data: it must never be restored.
        (
            "recoveryFile",
            format!("bottie-migration-1-{}-v1.sqlite3", uuid::Uuid::nil()).into(),
            "promotion marker: recovery name does not match the operation",
        ),
    ] {
        let path = test_database_path();
        drop(version_one_fixture(&path, "contract-source"));
        failed_start(&path, MigrationFault::AfterPromotionMarker);
        set_marker_field(&path, field, value);

        assert_eq!(
            failed_start_saying(&path, MigrationFault::None, UNFINISHED),
            [line]
        );
    }
}

#[test]
fn a_source_table_that_cannot_be_read_logs_the_snapshot_step() {
    let path = test_database_path();
    // A table with a managed name but no `id` column: the store passes its check, but the
    // snapshot of its rows cannot be taken.
    version_one_fixture(&path, "snapshot-source")
        .execute("CREATE TABLE provider_runs (unexpected TEXT)", [])
        .expect("unmanaged table should create");

    assert_eq!(
        failed_start(&path, MigrationFault::None),
        ["source snapshot: source rows: Error code 1: SQL logic error"]
    );
    assert!(!has_staging_copy(&path));
}

#[test]
fn the_candidate_and_safety_copy_checks_log_their_step() {
    for (fault, line) in [
        (
            MigrationFault::DuringCandidateValidation,
            "candidate check: injected fault",
        ),
        (
            MigrationFault::DuringSafetyCopyValidation,
            "safety copy: injected validation fault",
        ),
    ] {
        let path = test_database_path();
        drop(version_one_fixture(&path, "check-source"));

        assert_eq!(failed_start(&path, fault), [line]);
        assert!(!has_staging_copy(&path));
    }
}

#[test]
fn a_store_with_a_damaged_page_logs_the_quick_check() {
    let path = test_database_path();
    let fixture = version_one_fixture(&path, "damaged-source");
    // Leaving WAL mode writes every page into the main file, where the test can damage one.
    fixture
        .pragma_update(None, "journal_mode", "DELETE")
        .expect("WAL should check point into the main file");
    let root_page: i64 = fixture
        .query_row(
            "SELECT rootpage FROM sqlite_schema WHERE name = 'branches'",
            [],
            |row| row.get(0),
        )
        .expect("root page should read");
    let page_size: i64 = fixture
        .pragma_query_value(None, "page_size", |row| row.get(0))
        .expect("page size should read");
    drop(fixture);
    // Zero the table's root page. The file still opens, but that page is no longer a table page,
    // so `quick_check` reports damage as a result row, not as an SQLite error.
    let mut file = fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .expect("store should open for damage");
    file.seek(SeekFrom::Start(((root_page - 1) * page_size) as u64))
        .expect("root page should seek");
    file.write_all(&vec![0; page_size as usize])
        .expect("root page should be zeroed");
    drop(file);

    assert_eq!(
        failed_start(&path, MigrationFault::None),
        ["store check: quick_check found damage"]
    );
}
