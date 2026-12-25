//! Stable path- and database-redacted storage errors.

use serde::Serialize;

mod failure_log;

#[cfg(test)]
pub(super) use failure_log::LOGGED_STEPS;
#[cfg(not(test))]
pub(super) use failure_log::log_failures_beside;
pub(super) use failure_log::{log_failed, log_step, retry_unwritten_lines};

/// Stable storage failure returned across the native command boundary.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StorageError {
    /// Stable machine-readable failure category.
    pub(crate) code: &'static str,
    /// Human-readable failure safe to show in the interface.
    pub(crate) message: String,
    /// Path-free cause for the failure log (`during`) and Recent diagnostics (`log_text`). It is not serialized with
    /// the error, so no command result carries it (#319).
    #[serde(skip)]
    cause: Option<String>,
}

/// Two errors are equal when the user sees the same failure; the cause is not part of what a command returns.
impl PartialEq for StorageError {
    fn eq(&self, other: &Self) -> bool {
        (self.code, &self.message) == (other.code, &other.message)
    }
}

impl Eq for StorageError {}

impl StorageError {
    /// Creates an invalid-input failure.
    pub(crate) fn invalid(message: impl Into<String>) -> Self {
        Self {
            code: "invalid_request",
            message: message.into(),
            cause: None,
        }
    }

    /// Creates a missing-record failure.
    pub(super) fn not_found(message: impl Into<String>) -> Self {
        Self {
            code: "not_found",
            message: message.into(),
            cause: None,
        }
    }

    /// Creates an internal storage failure without exposing SQL or local paths.
    pub(crate) fn internal() -> Self {
        Self {
            code: "internal",
            message: "Bottie could not access its local conversation store.".into(),
            cause: None,
        }
    }

    /// Creates a stable staged-migration failure without exposing paths, SQL, or source data.
    pub(super) fn migration() -> Self {
        Self {
            code: "migration_failed",
            message: "Bottie could not safely update its local conversation store. Any existing conversations were kept."
                .into(),
            cause: None,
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
            cause: None,
        }
    }

    /// An interrupted update that this start can neither finish nor undo, because its marker cannot
    /// be read, or both its recovery point and the live store are bad (#319). The caller has logged
    /// why. Nothing was changed, but the live store may be half promoted and the copy may be
    /// damaged, so promise neither (#316).
    pub(super) fn migration_unfinished() -> Self {
        Self {
            code: "migration_failed",
            message: "Bottie found an unfinished update of its local conversation store and could not safely finish or undo it. \
                      Nothing was changed; do not delete anything in Bottie's data folder."
                .into(),
            cause: None,
        }
    }

    /// Attaches the cause that `during` logs and `log_text` returns. It must never contain a path: pass an error
    /// code, `sqlite_cause`, an `io::ErrorKind`, a `CheckFailed` or a fixed string.
    pub(super) fn because(self, cause: impl std::fmt::Display) -> Self {
        Self {
            cause: Some(cause.to_string()),
            ..self
        }
    }

    /// This error for the failure log or Recent diagnostics: its code, and its cause when it has one.
    pub(crate) fn log_text(&self) -> String {
        match &self.cause {
            Some(cause) => format!("{}: {cause}", self.code),
            None => self.code.to_owned(),
        }
    }

    /// Logs which step returned this error, with its code and cause, and passes the error on (#316).
    pub(super) fn during(step: &'static str) -> impl Fn(Self) -> Self {
        move |error| {
            log_step(step, error.log_text());
            error
        }
    }

    /// Rejects a database created by a newer application without mutating it.
    pub(super) fn newer_schema() -> Self {
        Self {
            code: "newer_schema",
            message: "This local conversation store needs a newer Bottie version.".into(),
            cause: None,
        }
    }

    /// Creates a stable failure while corrupt local data is awaiting guided recovery.
    pub(super) fn recovery_required() -> Self {
        Self {
            code: "recovery_required",
            message: "Bottie paused local conversation access until its data is recovered.".into(),
            cause: None,
        }
    }

    /// Creates a path-redacted file-export failure.
    pub(crate) fn export() -> Self {
        Self {
            code: "internal",
            message: "Bottie could not save the conversation export.".into(),
            cause: None,
        }
    }

    /// Creates a source-path-redacted attachment read failure.
    pub(crate) fn attachment_read() -> Self {
        Self {
            code: "invalid_request",
            message: "Bottie could not read that attachment.".into(),
            cause: None,
        }
    }

    /// Creates a path- and provider-payload-redacted generated-image failure.
    pub(crate) fn generated_image() -> Self {
        Self {
            code: "internal",
            message: "Bottie could not safely retain the generated image.".into(),
            cause: None,
        }
    }

    /// Creates a path-redacted SQLite-backup failure.
    pub(crate) fn backup() -> Self {
        Self {
            code: "internal",
            message: "Bottie could not save the local data backup.".into(),
            cause: None,
        }
    }

    /// Backup failure that names its cause, such as an `io::ErrorKind`, so diagnostics can tell a full
    /// disk from a locked folder (#258). The cause must never contain a path.
    pub(crate) fn backup_because(cause: impl std::fmt::Display) -> Self {
        Self {
            code: "internal",
            message: format!("Bottie could not save the local data backup ({cause})."),
            cause: Some(cause.to_string()),
        }
    }

    /// Backup failure from SQLite that keeps only SQLite's code and its fixed text (for example
    /// "Error code 13: database or disk is full"). SQLite's free-text message is
    /// dropped because it can name a file path (#258).
    pub(crate) fn backup_sqlite(error: rusqlite::Error) -> Self {
        error.sqlite_error().map_or_else(
            || Self::backup().because(sqlite_cause(&error)),
            Self::backup_because,
        )
    }

    /// Creates a path-redacted automatic-backup rotation failure.
    pub(crate) fn automatic_backup() -> Self {
        Self {
            code: "internal",
            message: "Bottie could not update its automatic local backups.".into(),
            cause: None,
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
            cause: Some(format!("{step}: {cause}")),
        }
    }

    /// Creates a validation failure for a selected database that is not a supported Bottie backup.
    pub(crate) fn invalid_backup() -> Self {
        Self {
            code: "invalid_request",
            message: "Choose a valid Bottie backup.".into(),
            cause: None,
        }
    }

    /// Creates a restore failure when native provider work still owns the live store.
    pub(crate) fn restore_while_active() -> Self {
        Self {
            code: "invalid_request",
            message: "Wait for the active response to finish before restoring local data.".into(),
            cause: None,
        }
    }

    /// Creates a busy failure, whose message asks the user to retry, when a background worker did not pause in time, e.g. during a model download.
    pub(crate) fn workers_busy() -> Self {
        Self {
            code: "invalid_request",
            message:
                "Bottie is still busy preparing local data in the background. Try again shortly."
                    .into(),
            cause: None,
        }
    }

    /// Explains that reindexing would clear vectors no running worker could rebuild this session.
    pub(crate) fn semantic_indexing_stopped() -> Self {
        Self {
            code: "internal",
            message: "Memory indexing is not running. Restart Bottie, then try reindexing again."
                .into(),
            cause: None,
        }
    }

    /// Creates a path-redacted SQLite-restore failure.
    pub(crate) fn restore() -> Self {
        Self {
            code: "internal",
            message: "Bottie could not restore the local data backup. The pre-restore safety copy was kept.".into(),
            cause: None,
        }
    }

    /// Creates a failure for a restore whose rollback also failed, so the live store may hold part of the backup.
    pub(crate) fn restore_rollback_failed() -> Self {
        Self {
            code: "internal",
            message: "Bottie could not restore the local data backup, and could not put your previous data back. \
                      It is kept in the pre-restore safety copy; restore that file before using Bottie further."
                .into(),
            cause: None,
        }
    }

    /// Creates a recovery failure that left the damaged data in place; recovery makes no pre-restore safety copy.
    pub(crate) fn recovery_failed() -> Self {
        Self {
            code: "internal",
            message: "Bottie could not restore the local data backup. The damaged data was left as it was.".into(),
            cause: None,
        }
    }

    /// Creates a failure for a restore that stopped unexpectedly without changing the live store, or after finishing.
    pub(crate) fn restore_interrupted() -> Self {
        Self {
            code: "internal",
            message: "Bottie's restore stopped unexpectedly. Your local data is either unchanged or fully restored; \
                      check your conversations before restoring again."
                .into(),
            cause: None,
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
            cause: None,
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
            cause: None,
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
            cause: None,
        }
    }

    /// Creates a failure when Bottie cannot preserve live data before restore.
    pub(crate) fn restore_safety_copy() -> Self {
        Self {
            code: "internal",
            message: "Bottie could not create the pre-restore safety copy. Your current data was not changed.".into(),
            cause: None,
        }
    }

    /// Creates a failure when damaged database files cannot be preserved before recovery.
    pub(crate) fn recovery_preservation() -> Self {
        Self {
            code: "internal",
            message: "Bottie could not preserve the damaged local data. Nothing was replaced."
                .into(),
            cause: None,
        }
    }

    /// Creates a stable failure when guided recovery has no verified managed snapshot.
    pub(crate) fn no_automatic_backup() -> Self {
        Self {
            code: "invalid_request",
            message: "No verified backup is available.".into(),
            cause: None,
        }
    }
}

impl From<rusqlite::Error> for StorageError {
    fn from(error: rusqlite::Error) -> Self {
        Self::internal().because(sqlite_cause(&error))
    }
}

impl From<std::io::Error> for StorageError {
    fn from(error: std::io::Error) -> Self {
        Self::internal().because(error.kind())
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
    fn a_cause_reaches_the_log_text_but_not_the_interface_or_a_comparison() {
        let error = StorageError::from(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_FULL),
            None,
        ));

        assert_eq!(
            error.log_text(),
            "internal: Error code 13: database or disk is full"
        );
        assert_eq!(error, StorageError::internal());
        assert_eq!(
            serde_json::to_value(&error).expect("error should serialize"),
            serde_json::to_value(StorageError::internal()).expect("error should serialize")
        );
    }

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
}
