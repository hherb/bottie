//! Tasks `run()` spawns at launch: the automatic-backup staging sweep and rotation on a normal start, the recovery
//! diagnostics when the store needs recovery, and the diagnostic for a settings file that cannot be used.

use crate::{
    diagnostics::{Diagnostics, record_diagnostic},
    storage::{self, ConversationStore},
};

/// Starts the non-blocking startup staging sweep and rotation, recording only path-redacted session diagnostics.
pub(crate) fn schedule_automatic_backup(
    conversations: ConversationStore,
    diagnostics: Diagnostics,
) {
    tauri::async_runtime::spawn(async move {
        // The sweep and folder check run on their own, so they are reported even when rotation returns an error.
        let rotation = tauri::async_runtime::spawn_blocking(move || {
            let sweep = conversations.sweep_automatic_backup_staging();
            let folder_warning = conversations.automatic_backup_folder_warning();
            (
                sweep.failed,
                folder_warning,
                conversations.rotate_automatic_backups(),
            )
        })
        .await;
        let (cleanup_failed, folder_warning, rotation) = match rotation {
            Ok((cleanup_failed, folder_warning, rotation)) => {
                (cleanup_failed, folder_warning, Ok(rotation))
            }
            Err(error) => (0, None, Err(error)),
        };
        let (level, event, detail) = match rotation {
            Ok(Ok(outcome)) => outcome.report(),
            Ok(Err(error)) => ("error", "Automatic backup failed", error.message),
            Err(_) => (
                "error",
                "Automatic backup failed",
                "The background backup worker stopped unexpectedly.".into(),
            ),
        };
        record_diagnostic(&diagnostics, level, event, None, Some(&detail)).await;
        if let Some(detail) = storage::staging_cleanup_warning(
            cleanup_failed,
            "automatic-backup",
            "the next launch retries them",
        ) {
            record_diagnostic(
                &diagnostics,
                "warn",
                "Automatic backup staging cleanup incomplete",
                None,
                Some(&detail),
            )
            .await;
        }
        record_backup_folder_warning(&diagnostics, folder_warning).await;
    });
}

/// Records why rotation or recovery may not see every automatic snapshot (#228).
async fn record_backup_folder_warning(diagnostics: &Diagnostics, warning: Option<String>) {
    if let Some(detail) = warning {
        record_diagnostic(
            diagnostics,
            "warn",
            "Automatic backup folder partly unreadable",
            None,
            Some(&detail),
        )
        .await;
    }
}

/// Spawns a task that records that the app started in recovery, and what its recovery points may be missing.
pub(crate) fn record_recovery_startup(
    recovery_conversations: ConversationStore,
    recovery_diagnostics: Diagnostics,
) {
    tauri::async_runtime::spawn(async move {
        record_diagnostic(
            &recovery_diagnostics,
            "error",
            "Local data recovery required",
            None,
            Some("SQLite integrity failed or an earlier restore did not finish; conversation access is paused"),
        )
        .await;
        // Rotation is skipped in recovery, so check the folder recovery restores from here, and
        // whether an unfinished restore's safety copy is missing from the recovery points (#287).
        let (folder_warning, copy_warning) = tauri::async_runtime::spawn_blocking(move || {
            (
                recovery_conversations.automatic_backup_folder_warning(),
                recovery_conversations.interrupted_restore_copy_warning(),
            )
        })
        .await
        .unwrap_or((None, Some("its safety copy could not be checked".into())));
        record_backup_folder_warning(&recovery_diagnostics, folder_warning).await;
        if let Some(reason) = copy_warning {
            record_diagnostic(
                &recovery_diagnostics,
                "warn",
                "Unfinished restore's safety copy not offered",
                None,
                Some(&format!(
                    "A restore may not have finished, and {reason}; any backup recovery offers may be older"
                )),
            )
            .await;
        }
    });
}

/// Spawns a task that records that Bottie started with the built-in settings, and why.
pub(crate) fn record_unusable_settings(detail: String, diagnostics: Diagnostics) {
    tauri::async_runtime::spawn(async move {
        record_diagnostic(
            &diagnostics,
            "error",
            "Provider settings could not be used",
            None,
            Some(&detail),
        )
        .await;
    });
}
