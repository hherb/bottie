//! Read-only schema, ledger, semantic-contract, and source-identity migration validation.

use std::path::Path;

use rusqlite::{Connection, ErrorCode, OpenFlags};

use super::{DEFAULT_PROFILE_ID, error::sqlite_cause, memory_semantic, migrate::migration_name};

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
/// The user still sees only the generic `migration_failed`. This text is for the log, so whoever
/// reads it can tell an I/O failure from damaged or missing data: callers pass it to
/// `StorageError::migration_step`. There is no `From` for `StorageError` on purpose, so a bare `?`
/// cannot drop it unlogged.
#[derive(Debug)]
pub(super) struct CheckFailed {
    /// The text for the log.
    cause: String,
    /// See `could_not_read`.
    could_not_read: bool,
}

impl CheckFailed {
    /// A check whose SQLite call failed: names the check and SQLite's code and fixed text.
    pub(super) fn sqlite(check: &'static str) -> impl Fn(rusqlite::Error) -> Self {
        move |error| Self {
            cause: format!("{check}: {}", sqlite_cause(&error)),
            // SQLite calling the file corrupt, or not a database, is a finding about the file. So is an error of
            // rusqlite's own, such as a value of the wrong type, which has no SQLite code.
            could_not_read: error.sqlite_error_code().is_some_and(|code| {
                !matches!(code, ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
            }),
        }
    }

    /// A check whose file-system call failed: names the call and its `io::ErrorKind`.
    pub(super) fn io(check: &str, error: &std::io::Error) -> Self {
        Self {
            cause: format!("{check}: {}", error.kind()),
            could_not_read: true,
        }
    }

    /// A check that ran and found the database is not what it must be.
    pub(super) fn mismatch(check: impl Into<String>) -> Self {
        Self {
            cause: check.into(),
            could_not_read: false,
        }
    }

    /// Whether the check stopped because the file could not be read (a busy, locked or unreachable file, an I/O
    /// error), so it says nothing about what the file holds. A restore must then not call a backup invalid (#329).
    pub(super) fn could_not_read(&self) -> bool {
        self.could_not_read
    }
}

impl std::fmt::Display for CheckFailed {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.cause)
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
    let version = schema_version(connection)?;
    if version < 1 {
        return Err(CheckFailed::mismatch(format!(
            "schema version {version} is not a Bottie store"
        )));
    }
    if version != expected_version {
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
    check_ledger(connection, version)?;
    if semantic
        && !memory_semantic::semantic_contract_matches(connection)
            .map_err(CheckFailed::sqlite("semantic contract"))?
    {
        return Err(CheckFailed::mismatch("semantic contract differs"));
    }
    Ok(())
}

/// Reads the schema version a store records for itself.
pub(super) fn schema_version(connection: &Connection) -> Result<i64, CheckFailed> {
    connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(CheckFailed::sqlite("schema version"))
}

/// Requires one exact migration name for every contiguous version through the expected version,
/// and names which of the three ways a ledger can differ it found (#316).
fn check_ledger(connection: &Connection, expected_version: i64) -> Result<(), CheckFailed> {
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
        return Err(CheckFailed::mismatch(format!(
            "migration ledger row count is {}, expected {expected_version}",
            rows.len()
        )));
    }
    for (index, (version, name)) in rows.iter().enumerate() {
        let expected = index as i64 + 1;
        if *version != expected {
            return Err(CheckFailed::mismatch(format!(
                "migration ledger row {expected} is version {version}"
            )));
        }
        // `migration_name` fails only for a version this build does not know. The stored name is
        // not printed: it is data from the file.
        if migration_name(expected).ok() != Some(name.as_str()) {
            return Err(CheckFailed::mismatch(format!(
                "migration ledger name for version {expected} differs"
            )));
        }
    }
    Ok(())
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
pub(super) fn table_exists(connection: &Connection, table: &str) -> Result<bool, CheckFailed> {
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

    /// Damages a fresh current store with `sql` and returns the failure its validation names.
    fn failure_after(sql: &str) -> String {
        let path = test_database_path();
        drop(ConversationStore::initialize(path.clone()).expect("storage should initialize"));
        // Foreign keys are off for the damage, so SQLite does not refuse it.
        Connection::open(&path)
            .and_then(|connection| {
                connection.execute_batch(&format!("PRAGMA foreign_keys = OFF; {sql}"))
            })
            .expect("damage should apply");
        validate_database(&path, CURRENT_SCHEMA_VERSION, true)
            .expect_err("a damaged store should fail")
            .to_string()
    }

    #[test]
    fn each_failed_check_names_itself() {
        let current = CURRENT_SCHEMA_VERSION;
        for (damage, failure) in [
            (
                "PRAGMA user_version = 3",
                format!("schema version 3, expected {current}"),
            ),
            (
                "PRAGMA user_version = 0",
                "schema version 0 is not a Bottie store".into(),
            ),
            (
                "INSERT INTO conversation_retention_policies (profile_id, period, updated_at_ms)
                 VALUES ('nobody', 'one_year', 1)",
                "1 foreign key violations".into(),
            ),
            (
                "DROP TABLE message_blocks",
                "table message_blocks is missing".into(),
            ),
            ("DELETE FROM profiles", "default profile is missing".into()),
            (
                "UPDATE schema_migrations SET name = 'renamed' WHERE version = 2",
                "migration ledger name for version 2 differs".into(),
            ),
            (
                "DELETE FROM schema_migrations WHERE version = 2",
                format!(
                    "migration ledger row count is {}, expected {current}",
                    current - 1
                ),
            ),
            (
                "UPDATE schema_migrations SET version = 99 WHERE version = 2",
                "migration ledger row 2 is version 3".into(),
            ),
            (
                "UPDATE memory_semantic_metadata SET index_generation = index_generation + 1",
                "semantic contract differs".into(),
            ),
            // A failed read is not a mismatch: the log names SQLite's cause.
            (
                "DROP TABLE memory_semantic_metadata",
                "semantic contract: Error code 1: SQL logic error".into(),
            ),
        ] {
            assert_eq!(failure_after(damage), failure, "{damage}");
        }
    }

    #[test]
    fn only_a_file_that_could_not_be_read_leaves_its_content_unjudged() {
        use rusqlite::ffi::{
            SQLITE_BUSY, SQLITE_CANTOPEN, SQLITE_CORRUPT, SQLITE_IOERR, SQLITE_NOTADB,
        };
        let sqlite = |code| {
            CheckFailed::sqlite("quick_check")(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(code),
                None,
            ))
        };

        for code in [SQLITE_IOERR, SQLITE_CANTOPEN, SQLITE_BUSY] {
            assert!(sqlite(code).could_not_read(), "{code}");
        }
        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert!(CheckFailed::io("read", &denied).could_not_read());

        for code in [SQLITE_CORRUPT, SQLITE_NOTADB] {
            assert!(!sqlite(code).could_not_read(), "{code}");
        }
        assert!(!CheckFailed::mismatch("table profiles is missing").could_not_read());
        // A value of the wrong type was read: the file is not what a backup must be.
        let wrong_type =
            rusqlite::Error::InvalidColumnType(0, "id".into(), rusqlite::types::Type::Null);
        assert!(!CheckFailed::sqlite("default profile")(wrong_type).could_not_read());
    }

    #[test]
    fn a_changed_source_row_set_is_named() {
        let path = test_database_path();
        let store = ConversationStore::initialize(path.clone()).expect("storage should initialize");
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
