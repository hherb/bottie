//! Read-only schema, ledger, semantic-contract, and source-identity migration validation.

use std::path::Path;

use rusqlite::{Connection, OpenFlags};

use super::{
    DEFAULT_PROFILE_ID, StorageError, error::sqlite_cause, memory_semantic, migrate::migration_name,
};

const REQUIRED_TABLES: &[&str] = &[
    "schema_migrations",
    "profiles",
    "conversations",
    "branches",
    "messages",
    "message_blocks",
];
const SOURCE_IDENTITIES: &[(&str, &str)] = &[
    ("profiles", "hex(CAST(id AS BLOB))"),
    ("conversations", "hex(CAST(id AS BLOB))"),
    ("branches", "hex(CAST(id AS BLOB))"),
    ("messages", "hex(CAST(id AS BLOB))"),
    ("message_blocks", "hex(CAST(id AS BLOB))"),
    ("provider_runs", "hex(CAST(id AS BLOB))"),
    ("usage_records", "hex(CAST(id AS BLOB))"),
    ("response_ratings", "hex(CAST(message_id AS BLOB))"),
    ("tool_invocations", "hex(CAST(id AS BLOB))"),
    ("tool_results", "hex(CAST(id AS BLOB))"),
    ("attachments", "hex(CAST(id AS BLOB))"),
    ("generated_assets", "hex(CAST(id AS BLOB))"),
    ("generated_image_requests", "hex(CAST(message_id AS BLOB))"),
    (
        "generated_asset_sources",
        "hex(CAST(generated_asset_id AS BLOB)) || ':' || ordinal",
    ),
    (
        "message_attachments",
        "hex(CAST(message_id AS BLOB)) || ':' || hex(CAST(attachment_id AS BLOB))",
    ),
    ("attachment_extractions", "hex(CAST(attachment_id AS BLOB))"),
    (
        "attachment_image_normalizations",
        "hex(CAST(attachment_id AS BLOB))",
    ),
    (
        "attachment_text_indexing",
        "hex(CAST(attachment_id AS BLOB))",
    ),
    (
        "conversation_attachments",
        "hex(CAST(conversation_id AS BLOB)) || ':' || hex(CAST(attachment_id AS BLOB))",
    ),
    (
        "conversation_memory_preferences",
        "hex(CAST(conversation_id AS BLOB))",
    ),
    (
        "conversation_retention_policies",
        "hex(CAST(profile_id AS BLOB))",
    ),
];

/// Stable identities from every user-owned source table present before migration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SourceSnapshot(Vec<(String, Vec<String>)>);

/// Names the validation check that failed and, when SQLite itself failed, SQLite's path-free
/// cause, such as "quick_check: Error code 11: database disk image is malformed" (#314).
///
/// The user still sees only the generic `migration_failed` (the `From` impl below); this text is
/// for the log, so a debugger can tell an I/O failure from damaged or missing data.
#[derive(Debug)]
pub(super) struct CheckFailed(String);

impl CheckFailed {
    /// A check whose SQLite call failed: logs the check and SQLite's code text.
    fn sqlite(check: &'static str) -> impl Fn(rusqlite::Error) -> Self {
        move |error| Self(format!("{check}: {}", sqlite_cause(&error)))
    }

    /// A check that ran and found the database is not what it must be.
    fn mismatch(check: impl Into<String>) -> Self {
        Self(check.into())
    }
}

impl std::fmt::Display for CheckFailed {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl From<CheckFailed> for StorageError {
    fn from(_: CheckFailed) -> Self {
        Self::migration()
    }
}

/// Validates integrity, foreign keys, exact ledger, profile, and current semantic metadata.
pub(super) fn validate_database(
    path: &Path,
    version: i64,
    semantic: bool,
) -> Result<(), CheckFailed> {
    let connection = read_only_connection(path)?;
    validate_connection(&connection, version, semantic)
}

/// Applies the exact database validation contract to one already-open connection.
pub(super) fn validate_connection(
    connection: &Connection,
    expected_version: i64,
    semantic: bool,
) -> Result<(), CheckFailed> {
    let quick_check: String = connection
        .pragma_query_value(None, "quick_check", |row| row.get(0))
        .map_err(CheckFailed::sqlite("quick_check"))?;
    if quick_check != "ok" {
        return Err(CheckFailed::mismatch("quick_check found damage"));
    }
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(CheckFailed::sqlite("schema version"))?;
    if version != expected_version || version < 1 {
        return Err(CheckFailed::mismatch(format!(
            "schema version {version}, expected {expected_version}"
        )));
    }
    let foreign_key_failures: i64 = connection
        .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
            row.get(0)
        })
        .map_err(CheckFailed::sqlite("foreign key check"))?;
    if foreign_key_failures != 0 {
        return Err(CheckFailed::mismatch(format!(
            "{foreign_key_failures} foreign key violations"
        )));
    }
    for table in REQUIRED_TABLES {
        if !table_exists(connection, table)? {
            return Err(CheckFailed::mismatch(format!("table {table} is missing")));
        }
    }
    let profile_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM profiles WHERE id = ?1",
            [DEFAULT_PROFILE_ID],
            |row| row.get(0),
        )
        .map_err(CheckFailed::sqlite("default profile"))?;
    if profile_count != 1 {
        return Err(CheckFailed::mismatch("default profile is missing"));
    }
    if !ledger_is_exact(connection, version)? {
        return Err(CheckFailed::mismatch("migration ledger differs"));
    }
    if semantic {
        // It reports no cause of its own: a failed read and a contract mismatch look the same.
        memory_semantic::validate_semantic_contract(connection)
            .map_err(|_| CheckFailed::mismatch("semantic contract differs or is unreadable"))?;
    }
    Ok(())
}

/// Requires one exact migration name for every contiguous version through the expected version.
fn ledger_is_exact(connection: &Connection, expected_version: i64) -> Result<bool, CheckFailed> {
    let mut statement = connection
        .prepare("SELECT version, name FROM schema_migrations ORDER BY version")
        .map_err(CheckFailed::sqlite("migration ledger"))?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })
        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
        .map_err(CheckFailed::sqlite("migration ledger"))?;
    if rows.len() != expected_version as usize {
        return Ok(false);
    }
    for (index, (version, name)) in rows.iter().enumerate() {
        let expected = index as i64 + 1;
        // `migration_name` fails only for a version this build does not know.
        if *version != expected || migration_name(expected).ok() != Some(name.as_str()) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Captures stable identities for every source table present before migration.
pub(super) fn source_snapshot(path: &Path) -> Result<SourceSnapshot, CheckFailed> {
    let connection = read_only_connection(path)?;
    let mut tables = Vec::new();
    for (table, identity) in SOURCE_IDENTITIES {
        if !table_exists(&connection, table)? {
            continue;
        }
        let sql = format!("SELECT {identity} FROM {table} ORDER BY 1");
        let identities = connection
            .prepare(&sql)
            .and_then(|mut statement| {
                statement
                    .query_map([], |row| row.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()
            })
            .map_err(CheckFailed::sqlite("source rows"))?;
        tables.push(((*table).to_owned(), identities));
    }
    Ok(SourceSnapshot(tables))
}

/// Rejects a candidate or restored source that lost or invented source identities.
pub(super) fn validate_source_snapshot(
    path: &Path,
    expected: &SourceSnapshot,
) -> Result<(), CheckFailed> {
    let actual = source_snapshot(path)?;
    let retained = SourceSnapshot(
        actual
            .0
            .into_iter()
            .filter(|(table, _)| {
                expected
                    .0
                    .iter()
                    .any(|(expected_table, _)| expected_table == table)
            })
            .collect(),
    );
    if &retained == expected {
        Ok(())
    } else {
        Err(CheckFailed::mismatch("source rows differ"))
    }
}

/// Opens a database without writable flags so preflight cannot create SQLite sidecars.
pub(super) fn read_only_connection(path: &Path) -> Result<Connection, CheckFailed> {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(CheckFailed::sqlite("read-only open"))
}

/// Returns whether a version-zero SQLite file contains no schema objects.
pub(super) fn schema_is_empty(connection: &Connection) -> Result<bool, CheckFailed> {
    connection
        .query_row(
            "SELECT NOT EXISTS (SELECT 1 FROM sqlite_schema)",
            [],
            |row| row.get(0),
        )
        .map_err(CheckFailed::sqlite("schema read"))
}

/// Returns whether one required source table exists.
fn table_exists(connection: &Connection, table: &str) -> Result<bool, CheckFailed> {
    connection
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1)",
            [table],
            |row| row.get(0),
        )
        .map_err(CheckFailed::sqlite("schema read"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{CURRENT_SCHEMA_VERSION, ConversationStore, tests::test_database_path};

    #[test]
    fn a_failed_open_names_the_open_and_sqlite_cause_but_not_the_path() {
        let path = test_database_path().with_file_name("missing.sqlite3");
        let failure = validate_database(&path, CURRENT_SCHEMA_VERSION, true)
            .expect_err("a missing file should fail")
            .to_string();
        assert!(failure.starts_with("read-only open: "), "{failure}");
        assert!(failure.contains("unable to open"), "{failure}");
        assert!(!failure.contains("missing.sqlite3"), "{failure}");
    }

    #[test]
    fn each_mismatch_names_the_check_that_failed() {
        let path = test_database_path();
        let store = ConversationStore::initialize(path.clone()).expect("storage should initialize");
        let wrong_version = validate_database(&path, CURRENT_SCHEMA_VERSION + 1, true)
            .expect_err("the wrong version should fail")
            .to_string();
        assert!(
            wrong_version.starts_with("schema version"),
            "{wrong_version}"
        );

        let before = source_snapshot(&path).expect("snapshot should read");
        store
            .create_conversation("Added after the snapshot")
            .expect("conversation should create");
        let differ = validate_source_snapshot(&path, &before)
            .expect_err("a new row should differ")
            .to_string();
        assert_eq!(differ, "source rows differ");
    }
}
