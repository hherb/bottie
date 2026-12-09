//! Exact path-free IPC outcomes for native backup and restore workflows.

use std::path::Path;

use serde::Serialize;

use crate::storage::{SkippedFiles, StorageError};

/// Result of one native backup Save-dialog interaction without exposing a filesystem path.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BackupOutcome {
    /// Whether a complete verified snapshot was written or the user cancelled the dialog.
    status: BackupStatus,
    /// Saved leaf filename, absent when the dialog was cancelled.
    file_name: Option<String>,
    /// Catalogued attachment or image files left out because they were absent from disk.
    missing_files: usize,
    /// Catalogued attachment or image files left out because they failed their checksum (#267).
    damaged_files: usize,
}

/// Stable native backup outcomes returned to the presentation layer.
#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum BackupStatus {
    /// The SQLite snapshot was written and verified successfully.
    Saved,
    /// The user closed the native dialog without selecting a destination.
    Cancelled,
}

/// Result of one native restore interaction without exposing any filesystem path.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RestoreOutcome {
    /// Whether a validated backup was restored or the user cancelled the interaction.
    status: RestoreStatus,
    /// Selected backup's leaf filename, absent when the interaction was cancelled.
    file_name: Option<String>,
    /// Application-private safety file or directory name, absent when cancelled.
    preserved_copy_name: Option<String>,
    /// Catalogued attachment or image files the restored data has no bytes for.
    missing_files: usize,
    /// The missing-file count failed after the restore, so `missing_files` is 0 only because it is unknown (#230).
    missing_files_unchecked: bool,
    /// Whether a background worker has stopped, so restored attachments and search wait for a restart.
    background_work_stopped: bool,
    /// Files the pre-restore safety copy left out because they were absent from disk (#269).
    safety_copy_missing_files: usize,
    /// Files the pre-restore safety copy left out because they failed their checksum (#269).
    safety_copy_damaged_files: usize,
    /// The recovery marker could not be removed, so the next launch asks for recovery again (#277).
    recovery_marker_left: bool,
}

/// Stable native restore outcomes returned to the presentation layer.
#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum RestoreStatus {
    /// The selected backup replaced the live store after validation and safety copy.
    Restored,
    /// The user closed either native dialog without completing a restore.
    Cancelled,
}

/// Builds the neutral outcome for a cancelled native backup picker.
pub(super) fn cancelled_backup() -> BackupOutcome {
    BackupOutcome {
        status: BackupStatus::Cancelled,
        file_name: None,
        missing_files: 0,
        damaged_files: 0,
    }
}

/// Builds a saved-backup outcome from only the selected leaf filename.
pub(super) fn saved_backup(path: &Path, fallback: &str, skipped: SkippedFiles) -> BackupOutcome {
    BackupOutcome {
        status: BackupStatus::Saved,
        file_name: Some(leaf_name(path, fallback)),
        missing_files: skipped.missing,
        damaged_files: skipped.damaged,
    }
}

/// Path-free diagnostic detail for a manual backup or pre-restore safety copy that left files out,
/// or `None` when it left none.
pub(super) fn skipped_files_detail(skipped: SkippedFiles) -> Option<String> {
    let mut parts = Vec::new();
    if skipped.missing > 0 {
        parts.push(format!(
            "{} missing attachment or image file(s) left out",
            skipped.missing
        ));
    }
    if skipped.damaged > 0 {
        parts.push(format!(
            "{} damaged attachment or image file(s) left out because they failed their checksum, \
             which can mean a failing disk; automatic backups may still hold their bytes",
            skipped.damaged
        ));
    }
    (!parts.is_empty()).then(|| parts.join("; "))
}

/// Path-free diagnostic detail naming the safety copy to restore after a restore's rollback failed.
pub(super) fn rollback_failed_detail(safety_path: &Path) -> String {
    format!(
        "Restore the pre-restore safety copy {} before using Bottie further",
        leaf_name(safety_path, "pre-restore safety copy")
    )
}

/// Path-free diagnostic detail naming the damaged-data folder after a recovery could not put its files back (#276).
pub(super) fn recovery_rollback_failed_detail(preservation: &Path) -> String {
    format!(
        "The damaged data files are kept in {}; do not delete that folder. Restore a backup again before using Bottie further",
        leaf_name(preservation, "damaged-data folder")
    )
}

/// Path-free diagnostic for a recovery pause the marker file disagrees with (#277), or `None` when they agree.
///
/// `paused` is whether the store needs recovery now, `saved` whether its marker file exists, which makes the next
/// launch start in recovery.
pub(super) fn recovery_pause_mismatch_detail(paused: bool, saved: bool) -> Option<&'static str> {
    match (paused, saved) {
        (true, false) => Some(
            "Bottie could not save the recovery pause, so a relaunch would open the local data as it is now. \
             Restore a backup before relaunching Bottie",
        ),
        (false, true) => Some(
            "Bottie could not clear its recovery marker, so it will ask for recovery again at the next launch; \
             the latest recovery point it offers may undo this restore",
        ),
        _ => None,
    }
}

/// Adds a recovery-pause mismatch detail (#277) to a failed restore's message, so the user sees it in the restore
/// feedback and not only in diagnostics, which a relaunch clears.
pub(super) fn with_pause_mismatch(mut error: StorageError, mismatch: Option<&str>) -> StorageError {
    if let Some(detail) = mismatch {
        error.message = format!("{} {detail}.", error.message);
    }
    error
}

/// Chooses the error for a restore worker that panicked (#275), claiming only what the store state shows.
///
/// `paused` is whether the store now needs recovery, `recovering` whether it already did before the restore,
/// and `preserved` whether the damaged-data folder holds moved files.
pub(super) fn panicked_restore_error(
    paused: bool,
    recovering: bool,
    preserved: bool,
) -> StorageError {
    match (paused, recovering, preserved) {
        (false, _, _) => StorageError::restore_interrupted(),
        (true, false, _) => StorageError::restore_rollback_failed(),
        (true, true, true) => StorageError::recovery_rollback_failed(),
        (true, true, false) => StorageError::recovery_failed(),
    }
}

/// Builds the neutral outcome shared by restore picker and confirmation cancellation.
pub(super) fn cancelled_restore() -> RestoreOutcome {
    RestoreOutcome {
        status: RestoreStatus::Cancelled,
        file_name: None,
        preserved_copy_name: None,
        missing_files: 0,
        missing_files_unchecked: false,
        background_work_stopped: false,
        safety_copy_missing_files: 0,
        safety_copy_damaged_files: 0,
        recovery_marker_left: false,
    }
}

/// Builds a restored outcome from path-free selected and preserved leaf labels.
///
/// `missing_files` is `None` when the post-restore count failed. `safety_copy_skipped` counts the
/// files the pre-restore safety copy left out (always none for a corrupt-store recovery).
pub(super) fn restored(
    selected_name: String,
    preserved_path: &Path,
    preserved_fallback: &str,
    missing_files: Option<usize>,
    background_work_stopped: bool,
    safety_copy_skipped: SkippedFiles,
    recovery_marker_left: bool,
) -> RestoreOutcome {
    RestoreOutcome {
        status: RestoreStatus::Restored,
        file_name: Some(selected_name),
        preserved_copy_name: Some(leaf_name(preserved_path, preserved_fallback)),
        missing_files: missing_files.unwrap_or(0),
        missing_files_unchecked: missing_files.is_none(),
        background_work_stopped,
        safety_copy_missing_files: safety_copy_skipped.missing,
        safety_copy_damaged_files: safety_copy_skipped.damaged,
        recovery_marker_left,
    }
}

/// Returns one Unicode leaf filename or a stable path-free fallback.
pub(super) fn leaf_name(path: &Path, fallback: &str) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(fallback)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use std::{io, path::Path};

    use serde_json::json;

    use super::*;

    #[test]
    fn backup_and_restore_outcomes_serialize_only_leaf_metadata() {
        let backup = saved_backup(
            Path::new("/Users/alice/Documents/private/bottie backup.sqlite3"),
            "bottie-backup.sqlite3",
            SkippedFiles {
                missing: 2,
                damaged: 1,
            },
        );
        let restore = restored(
            "selected backup.sqlite3".into(),
            Path::new("/Users/alice/Library/Application Support/Bottie/pre-restore.sqlite3"),
            "Bottie preserved local data",
            Some(1),
            true,
            SkippedFiles {
                missing: 3,
                damaged: 4,
            },
            true,
        );
        let unchecked = restored(
            "selected backup.sqlite3".into(),
            Path::new("/private/pre-restore.sqlite3"),
            "Bottie preserved local data",
            None,
            false,
            SkippedFiles::default(),
            false,
        );

        assert_eq!(
            serde_json::to_value(backup).expect("backup outcome should serialize"),
            json!({
                "status": "saved",
                "fileName": "bottie backup.sqlite3",
                "missingFiles": 2,
                "damagedFiles": 1
            })
        );
        assert_eq!(
            serde_json::to_value(restore).expect("restore outcome should serialize"),
            json!({
                "status": "restored",
                "fileName": "selected backup.sqlite3",
                "preservedCopyName": "pre-restore.sqlite3",
                "missingFiles": 1,
                "missingFilesUnchecked": false,
                "backgroundWorkStopped": true,
                "safetyCopyMissingFiles": 3,
                "safetyCopyDamagedFiles": 4,
                "recoveryMarkerLeft": true
            })
        );
        let unchecked = serde_json::to_value(unchecked).expect("restore outcome should serialize");
        assert_eq!(unchecked["missingFiles"], json!(0));
        assert_eq!(unchecked["missingFilesUnchecked"], json!(true));
    }

    #[test]
    fn cancelled_file_workflows_return_no_filename_or_path() {
        assert_eq!(
            serde_json::to_value(cancelled_backup()).expect("backup cancellation should serialize"),
            json!({"status": "cancelled", "fileName": null, "missingFiles": 0, "damagedFiles": 0})
        );
        assert_eq!(
            serde_json::to_value(cancelled_restore())
                .expect("restore cancellation should serialize"),
            json!({
                "status": "cancelled",
                "fileName": null,
                "preservedCopyName": null,
                "missingFiles": 0,
                "missingFilesUnchecked": false,
                "backgroundWorkStopped": false,
                "safetyCopyMissingFiles": 0,
                "safetyCopyDamagedFiles": 0,
                "recoveryMarkerLeft": false
            })
        );
    }

    #[test]
    fn skipped_files_detail_names_missing_and_damaged_files_apart() {
        let skipped = |missing, damaged| SkippedFiles { missing, damaged };
        assert_eq!(skipped_files_detail(skipped(0, 0)), None);
        assert_eq!(
            skipped_files_detail(skipped(2, 0)).as_deref(),
            Some("2 missing attachment or image file(s) left out")
        );
        let damaged_only =
            skipped_files_detail(skipped(0, 1)).expect("damage alone should be reported");
        assert!(damaged_only.starts_with("1 damaged attachment or image file(s) left out"));
        assert!(damaged_only.contains("failing disk"));
        let both = skipped_files_detail(skipped(1, 3)).expect("damage should be reported");
        assert!(both.starts_with("1 missing attachment or image file(s) left out; 3 damaged"));
        assert!(both.contains("failing disk"));
    }

    #[test]
    fn recovery_pause_mismatch_is_reported_only_when_the_marker_disagrees() {
        assert_eq!(recovery_pause_mismatch_detail(false, false), None);
        assert_eq!(recovery_pause_mismatch_detail(true, true), None);
        let unsaved = recovery_pause_mismatch_detail(true, false).expect("unsaved pause");
        assert!(unsaved.contains("before relaunching"));
        let stale = recovery_pause_mismatch_detail(false, true).expect("stale marker");
        assert!(stale.contains("next launch"));
    }

    #[test]
    fn a_failed_restore_carries_an_unsaved_pause_in_its_message() {
        let failed = StorageError::restore_rollback_failed();
        assert_eq!(with_pause_mismatch(failed.clone(), None), failed);

        let unsaved = recovery_pause_mismatch_detail(true, false);
        let reported = with_pause_mismatch(failed.clone(), unsaved);

        assert_eq!(reported.code, failed.code);
        assert!(reported.message.starts_with(&failed.message));
        assert!(reported.message.ends_with("before relaunching Bottie."));
    }

    #[test]
    fn rollback_failed_detail_names_the_safety_copy_without_its_folder() {
        let detail = rollback_failed_detail(Path::new(
            "/Users/alice/Library/bottie/bottie-pre-restore-20261207.sqlite3",
        ));

        assert!(detail.contains("bottie-pre-restore-20261207.sqlite3"));
        assert!(!detail.contains("/Users/alice"));
    }

    #[test]
    fn a_panicked_restore_reports_only_what_is_known_about_the_live_store() {
        // Paused, not recovering: the live store may hold part of the backup (#275).
        assert_eq!(
            panicked_restore_error(true, false, false),
            StorageError::restore_rollback_failed()
        );
        // Recovering with damaged files moved away: they may not be back in place (#276).
        assert_eq!(
            panicked_restore_error(true, true, true),
            StorageError::recovery_rollback_failed()
        );
        // Recovering with nothing moved yet: the damaged data is where it was.
        assert_eq!(
            panicked_restore_error(true, true, false),
            StorageError::recovery_failed()
        );
        // Not paused: the store is either untouched or fully restored, never "rolled back".
        for recovering in [false, true] {
            assert_eq!(
                panicked_restore_error(false, recovering, true),
                StorageError::restore_interrupted()
            );
        }
    }

    #[test]
    fn recovery_rollback_failed_detail_names_the_folder_without_its_parent() {
        let detail = recovery_rollback_failed_detail(Path::new(
            "/Users/alice/Library/bottie/bottie-damaged-data-20261208-abc",
        ));

        assert!(detail.contains("bottie-damaged-data-20261208-abc"));
        assert!(!detail.contains("/Users/alice"));
    }

    #[test]
    fn filesystem_failures_serialize_without_native_error_detail() {
        let errors = [
            StorageError::from(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "permission denied: /Users/alice/private/bottie.sqlite3",
            )),
            StorageError::attachment_read(),
            StorageError::export(),
            StorageError::backup(),
            StorageError::invalid_backup(),
            StorageError::restore(),
            StorageError::restore_safety_copy(),
            StorageError::restore_rollback_failed(),
        ];
        let serialized = serde_json::to_string(&errors).expect("storage failures should serialize");

        assert!(!serialized.contains("/Users/alice"));
        assert!(!serialized.contains("permission denied"));
        assert!(!serialized.contains("sqlite3"));
        assert!(serialized.contains("invalid_request"));
        assert!(serialized.contains("internal"));
    }
}
