//! Stable path- and database-redacted storage errors.

use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::OnceLock,
};

use serde::Serialize;

/// Name of the failure log, kept beside the store in Bottie's data folder.
const FAILURE_LOG_FILE: &str = "storage-failures.log";
/// Largest failure log kept. A failed start adds a few lines of about 100 bytes each.
const FAILURE_LOG_MAX_BYTES: u64 = 64 * 1_024;

/// The file `log_step` appends to, named once by `log_failures_beside`.
static FAILURE_LOG: OnceLock<PathBuf> = OnceLock::new();

/// Stable storage failure returned across the native command boundary.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StorageError {
    /// Stable machine-readable failure category.
    pub(crate) code: &'static str,
    /// Human-readable failure safe to show in the interface.
    pub(crate) message: String,
}

impl StorageError {
    /// Creates an invalid-input failure.
    pub(crate) fn invalid(message: impl Into<String>) -> Self {
        Self {
            code: "invalid_request",
            message: message.into(),
        }
    }

    /// Creates a missing-record failure.
    pub(super) fn not_found(message: impl Into<String>) -> Self {
        Self {
            code: "not_found",
            message: message.into(),
        }
    }

    /// Creates an internal storage failure without exposing SQL or local paths.
    pub(crate) fn internal() -> Self {
        Self {
            code: "internal",
            message: "Bottie could not access its local conversation store.".into(),
        }
    }

    /// Creates a stable staged-migration failure without exposing paths, SQL, or source data.
    pub(super) fn migration() -> Self {
        Self {
            code: "migration_failed",
            message: "Bottie could not safely update its local conversation store. Any existing conversations were kept."
                .into(),
        }
    }

    /// Logs which migration step failed and why (see `log_step`), then returns the generic
    /// `migration()` failure the user sees (#310). `cause` must never contain a path: pass an
    /// error code, `sqlite_cause`, a `CheckFailed` or a fixed string.
    pub(super) fn migration_step(step: &str, cause: impl std::fmt::Display) -> Self {
        log_step(step, cause);
        Self::migration()
    }

    /// Like `migration_step`, for an update that failed and whose rollback failed too (#316).
    /// The live store is then not known to be good, so the message must not say the
    /// conversations were kept: it points at the recovery point the update made first.
    pub(super) fn migration_not_put_back(step: &str, cause: impl std::fmt::Display) -> Self {
        log_step(step, cause);
        Self {
            code: "migration_failed",
            message: "Bottie could not safely update its local conversation store, and could not put your previous data back. \
                      A copy from before the update is in the migration-backups folder of Bottie's data folder; do not delete it."
                .into(),
        }
    }

    /// Rejects a database created by a newer application without mutating it.
    pub(super) fn newer_schema() -> Self {
        Self {
            code: "newer_schema",
            message: "This local conversation store needs a newer Bottie version.".into(),
        }
    }

    /// Creates a stable failure while corrupt local data is awaiting guided recovery.
    pub(super) fn recovery_required() -> Self {
        Self {
            code: "recovery_required",
            message: "Bottie paused local conversation access until its data is recovered.".into(),
        }
    }

    /// Creates a path-redacted file-export failure.
    pub(crate) fn export() -> Self {
        Self {
            code: "internal",
            message: "Bottie could not save the conversation export.".into(),
        }
    }

    /// Creates a source-path-redacted attachment read failure.
    pub(crate) fn attachment_read() -> Self {
        Self {
            code: "invalid_request",
            message: "Bottie could not read that attachment.".into(),
        }
    }

    /// Creates a path- and provider-payload-redacted generated-image failure.
    pub(crate) fn generated_image() -> Self {
        Self {
            code: "internal",
            message: "Bottie could not safely retain the generated image.".into(),
        }
    }

    /// Creates a path-redacted SQLite-backup failure.
    pub(crate) fn backup() -> Self {
        Self {
            code: "internal",
            message: "Bottie could not save the local data backup.".into(),
        }
    }

    /// Backup failure that names its cause, such as an `io::ErrorKind`, so diagnostics can tell a full
    /// disk from a locked folder (#258). The cause must never contain a path.
    pub(crate) fn backup_because(cause: impl std::fmt::Display) -> Self {
        Self {
            code: "internal",
            message: format!("Bottie could not save the local data backup ({cause})."),
        }
    }

    /// Backup failure from SQLite that keeps only SQLite's code and its fixed text (for example
    /// "Error code 13: database or disk is full"). SQLite's free-text message is
    /// dropped because it can name a file path (#258).
    pub(crate) fn backup_sqlite(error: rusqlite::Error) -> Self {
        error
            .sqlite_error()
            .map_or_else(Self::backup, Self::backup_because)
    }

    /// Creates a path-redacted automatic-backup rotation failure.
    pub(crate) fn automatic_backup() -> Self {
        Self {
            code: "internal",
            message: "Bottie could not update its automatic local backups.".into(),
        }
    }

    /// Automatic-backup failure that names the failed step and its cause, so diagnostics can tell a
    /// full disk from a read-only or locked folder (#255). Neither part may contain a path.
    pub(crate) fn automatic_backup_during(step: &str, cause: impl std::fmt::Display) -> Self {
        Self {
            code: "internal",
            message: format!(
                "Bottie could not update its automatic local backups ({step}: {cause})."
            ),
        }
    }

    /// Creates a validation failure for a selected database that is not a supported Bottie backup.
    pub(crate) fn invalid_backup() -> Self {
        Self {
            code: "invalid_request",
            message: "Choose a valid Bottie backup.".into(),
        }
    }

    /// Creates a restore failure when native provider work still owns the live store.
    pub(crate) fn restore_while_active() -> Self {
        Self {
            code: "invalid_request",
            message: "Wait for the active response to finish before restoring local data.".into(),
        }
    }

    /// Creates a busy failure, whose message asks the user to retry, when a background worker did not pause in time, e.g. during a model download.
    pub(crate) fn workers_busy() -> Self {
        Self {
            code: "invalid_request",
            message:
                "Bottie is still busy preparing local data in the background. Try again shortly."
                    .into(),
        }
    }

    /// Explains that reindexing would clear vectors no running worker could rebuild this session.
    pub(crate) fn semantic_indexing_stopped() -> Self {
        Self {
            code: "internal",
            message: "Memory indexing is not running. Restart Bottie, then try reindexing again."
                .into(),
        }
    }

    /// Creates a path-redacted SQLite-restore failure.
    pub(crate) fn restore() -> Self {
        Self {
            code: "internal",
            message: "Bottie could not restore the local data backup. The pre-restore safety copy was kept.".into(),
        }
    }

    /// Creates a failure for a restore whose rollback also failed, so the live store may hold part of the backup.
    pub(crate) fn restore_rollback_failed() -> Self {
        Self {
            code: "internal",
            message: "Bottie could not restore the local data backup, and could not put your previous data back. \
                      It is kept in the pre-restore safety copy; restore that file before using Bottie further."
                .into(),
        }
    }

    /// Creates a recovery failure that left the damaged data in place; recovery makes no pre-restore safety copy.
    pub(crate) fn recovery_failed() -> Self {
        Self {
            code: "internal",
            message: "Bottie could not restore the local data backup. The damaged data was left as it was.".into(),
        }
    }

    /// Creates a failure for a restore that stopped unexpectedly without changing the live store, or after finishing.
    pub(crate) fn restore_interrupted() -> Self {
        Self {
            code: "internal",
            message: "Bottie's restore stopped unexpectedly. Your local data is either unchanged or fully restored; \
                      check your conversations before restoring again."
                .into(),
        }
    }

    /// Creates a failure for a corrupt-store recovery that could not put the moved damaged files back (#276),
    /// so the live database path may be empty or hold only part of the damaged bundle.
    pub(crate) fn recovery_rollback_failed() -> Self {
        Self {
            code: "internal",
            message: "Bottie could not restore the local data backup, and could not put the damaged data files back. \
                      They are kept in the damaged-data folder; do not delete it. Restore a backup again before using Bottie further."
                .into(),
        }
    }

    /// Creates a failure for a recovery that put the damaged files back but could not remove all it had installed
    /// (#279): a leftover WAL or content folder would mix the backup's data into the damaged data.
    pub(crate) fn recovery_leftovers() -> Self {
        Self {
            code: "internal",
            message: "Bottie could not restore the local data backup. The damaged data was put back, but some files \
                      from the failed restore could not be removed. Restore a backup again before using Bottie further."
                .into(),
        }
    }

    /// Creates a failure for a restore that stopped before changing anything, naming a path-free cause such as an
    /// `io::ErrorKind`, so a full disk and a permission problem read differently (#287).
    pub(crate) fn restore_not_started(cause: impl std::fmt::Display) -> Self {
        Self {
            code: "internal",
            message: format!(
                "Bottie could not start the restore ({cause}). Your current data was not changed."
            ),
        }
    }

    /// Creates a failure when Bottie cannot preserve live data before restore.
    pub(crate) fn restore_safety_copy() -> Self {
        Self {
            code: "internal",
            message: "Bottie could not create the pre-restore safety copy. Your current data was not changed.".into(),
        }
    }

    /// Creates a failure when damaged database files cannot be preserved before recovery.
    pub(crate) fn recovery_preservation() -> Self {
        Self {
            code: "internal",
            message: "Bottie could not preserve the damaged local data. Nothing was replaced."
                .into(),
        }
    }

    /// Creates a stable failure when guided recovery has no verified managed snapshot.
    pub(crate) fn no_automatic_backup() -> Self {
        Self {
            code: "invalid_request",
            message: "No verified backup is available.".into(),
        }
    }
}

impl From<rusqlite::Error> for StorageError {
    fn from(_: rusqlite::Error) -> Self {
        Self::internal()
    }
}

#[cfg(test)]
thread_local! {
    /// Every "step: cause" `log_step` logged on this test's thread, so tests can pin them.
    pub(super) static LOGGED_STEPS: std::cell::RefCell<Vec<String>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Logs one failed step of opening, updating or cleaning up the store, as "step: cause".
///
/// The user only ever sees a generic message, so this line is what tells a full disk from a
/// damaged file. It goes to stderr and, once `log_failures_beside` has named it, to the failure
/// log: a release build started from the Finder or the Start menu shows no stderr (#316).
/// Neither part may contain a path or stored data.
pub(super) fn log_step(step: &str, cause: impl std::fmt::Display) {
    let line = format!("{step}: {cause}");
    eprintln!("[bottie] conversation store: {line}");
    if let Some(path) = FAILURE_LOG.get() {
        append_failure_line(path, &line);
    }
    #[cfg(test)]
    LOGGED_STEPS.with_borrow_mut(|steps| steps.push(line));
}

/// Keeps every later `log_step` line in `storage-failures.log` beside the store at `store`.
/// Call it once, before the store is opened; only the first call names the file.
pub(super) fn log_failures_beside(store: &Path) {
    let _ = FAILURE_LOG.set(store.with_file_name(FAILURE_LOG_FILE));
}

/// Appends one line to the failure log, with the UTC time it was written.
fn append_failure_line(path: &Path, line: &str) {
    // shortcut: a log past the size limit starts over and loses its older lines; rotate into a
    // second file if that history is ever needed.
    if fs::metadata(path).is_ok_and(|metadata| metadata.len() > FAILURE_LOG_MAX_BYTES) {
        let _ = fs::remove_file(path);
    }
    let written_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    // A failed write has nowhere to be reported: stderr already has the line.
    let _ = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut file| writeln!(file, "{written_at} {line}"));
}

impl From<std::io::Error> for StorageError {
    fn from(_: std::io::Error) -> Self {
        Self::internal()
    }
}

/// SQLite's code and fixed text for an error, such as "Error code 13: database or disk is full".
/// SQLite's own message is left out because it can name a file path.
pub(super) fn sqlite_cause(error: &rusqlite::Error) -> String {
    match error {
        // A statement SQLite refused to prepare carries SQLite's code too, but rusqlite's own
        // `sqlite_error()` does not return it (#316).
        rusqlite::Error::SqliteFailure(code, _)
        | rusqlite::Error::SqlInputError { error: code, .. } => code.to_string(),
        // rusqlite's own errors, such as a column of the wrong type: only the variant's name,
        // because its fields can hold a path, SQL text or stored data.
        other => {
            let variant: String = format!("{other:?}")
                .chars()
                .take_while(char::is_ascii_alphanumeric)
                .collect();
            format!("not a SQLite failure: {variant}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_cause_keeps_the_code_text_and_drops_a_message_that_names_a_path() {
        let error = rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_FULL),
            Some("cannot write /Users/someone/Bottie/conversations.sqlite3".into()),
        );
        let cause = sqlite_cause(&error);
        assert!(cause.contains("disk is full"), "{cause}");
        assert!(!cause.contains("/Users"), "{cause}");
    }

    #[test]
    fn sqlite_cause_names_a_refused_statement_and_only_the_variant_of_other_errors() {
        let connection = rusqlite::Connection::open_in_memory().expect("memory store should open");
        let refused = connection
            .prepare("SELECT missing FROM nowhere")
            .expect_err("a missing table should refuse the statement");
        assert_eq!(sqlite_cause(&refused), "Error code 1: SQL logic error");

        let wrong_type = rusqlite::Error::InvalidColumnType(
            0,
            "/Users/someone/secret".into(),
            rusqlite::types::Type::Null,
        );
        assert_eq!(
            sqlite_cause(&wrong_type),
            "not a SQLite failure: InvalidColumnType"
        );
    }

    #[test]
    fn the_failure_log_keeps_timestamped_lines_and_starts_over_when_too_large() {
        let directory = std::env::temp_dir().join(format!("bottie-log-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&directory).expect("test directory should create");
        let log = directory.join(FAILURE_LOG_FILE);

        append_failure_line(&log, "safety copy: Error code 13: database or disk is full");
        append_failure_line(&log, "store check: quick_check found damage");

        let text = fs::read_to_string(&log).expect("log should read");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text}");
        // An RFC 3339 UTC time, a space, then the line: "2026-12-21T09:30:00Z step: cause".
        assert_eq!(&lines[0][19..21], "Z ", "{text}");
        assert!(
            lines[0].ends_with(" safety copy: Error code 13: database or disk is full"),
            "{text}"
        );
        assert!(
            lines[1].ends_with(" store check: quick_check found damage"),
            "{text}"
        );

        fs::write(&log, vec![b'x'; FAILURE_LOG_MAX_BYTES as usize + 1]).expect("log should grow");
        append_failure_line(&log, "after the limit");
        let text = fs::read_to_string(&log).expect("log should read");
        assert_eq!(
            text.lines().count(),
            1,
            "the oversized log should start over"
        );
        assert!(text.ends_with(" after the limit\n"), "{text}");
    }

    #[test]
    fn a_logged_step_reaches_the_named_failure_log() {
        // Nothing else names the file in a test process (`initialize_for_app` skips it), so this
        // call always does. Other tests' lines land in the same file, hence `contains` below.
        let directory = std::env::temp_dir().join(format!("bottie-log-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&directory).expect("test directory should create");
        log_failures_beside(&directory.join("bottie.sqlite3"));
        let log = FAILURE_LOG.get().expect("a failure log should be named");
        assert!(log.ends_with(FAILURE_LOG_FILE));
        let probe = format!("wiring probe {}", uuid::Uuid::new_v4());

        let error = StorageError::migration_step(&probe, "cause");

        assert_eq!(error.code, "migration_failed");
        let text = fs::read_to_string(log).expect("log should read");
        assert!(text.contains(&format!(" {probe}: cause\n")), "{text}");
    }
}
