//! Native backup and restore commands, which hold the storage-management lock across their dialogs.

use std::path::Path;

use tauri::{AppHandle, State};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

use super::outcomes::{
    BackupOutcome, RestoreOutcome, cancelled_backup, cancelled_restore, leaf_name,
    panicked_restore_error, recovery_pause_mismatch_detail, recovery_rollback_failed_detail,
    restored, rollback_failed_detail, saved_backup, skipped_files_detail, with_pause_mismatch,
};
use crate::{
    AppState,
    diagnostics::record_diagnostic,
    run_cancellation::{IdleGeneration, lock_idle_generation},
    storage::{
        SkippedFiles, StorageError, settle_sidecars_left_aside, sidecars_left_aside_warning,
        staging_cleanup_warning, sweep_manual_backup_staging,
    },
};

const SQLITE_FILTER_NAME: &str = "SQLite database";
const SQLITE_EXTENSIONS: &[&str] = &["sqlite3", "db"];
const BACKUP_FILE_NAME: &str = "bottie-backup.sqlite3";

#[tauri::command]
/// Saves a consistent snapshot with embedded attachment bytes through a Rust-owned native dialog.
pub(crate) async fn backup_conversation_store(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<BackupOutcome, StorageError> {
    let _management = state.storage_management.lock().await;
    let selected = app
        .dialog()
        .file()
        .set_title("Back up Bottie local data")
        .set_file_name(BACKUP_FILE_NAME)
        .add_filter(SQLITE_FILTER_NAME, SQLITE_EXTENSIONS)
        .blocking_save_file();
    let Some(selected) = selected else {
        return Ok(cancelled_backup());
    };
    let path = selected.into_path().map_err(|_| StorageError::backup())?;
    let conversations = state.conversations.clone();
    let backup_path = path.clone();
    let (left_aside, cleanup_failed, backup) = tauri::async_runtime::spawn_blocking(move || {
        // First, so an earlier backup that an interrupted one left without its WAL is whole again before this
        // backup replaces it or fails (#333).
        let left_aside = settle_sidecars_left_aside(&backup_path);
        let sweep = sweep_manual_backup_staging(&backup_path);
        (
            left_aside,
            sweep.failed,
            conversations.backup_to(&backup_path),
        )
    })
    .await
    .map_err(|_| StorageError::backup())?;
    if let Some(detail) = sidecars_left_aside_warning(&left_aside) {
        record_diagnostic(
            &state.diagnostics,
            "warn",
            "Files of an earlier backup were left aside",
            None,
            Some(&detail),
        )
        .await;
    }
    // Reported before the backup's own result, so a failed backup still names the staging it could not clear.
    if let Some(detail) = staging_cleanup_warning(
        cleanup_failed,
        "backup",
        "the next backup into that folder retries them",
    ) {
        record_diagnostic(
            &state.diagnostics,
            "warn",
            "Backup staging cleanup incomplete",
            None,
            Some(&detail),
        )
        .await;
    }
    let skipped = backup?;
    if let Some(detail) = skipped_files_detail(skipped) {
        record_diagnostic(
            &state.diagnostics,
            "warn",
            "Backup saved without missing or damaged files",
            None,
            Some(&detail),
        )
        .await;
    }
    Ok(saved_backup(&path, BACKUP_FILE_NAME, skipped))
}

#[tauri::command]
/// Restores a validated Bottie backup after creating an application-private safety snapshot.
pub(crate) async fn restore_conversation_store(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<RestoreOutcome, StorageError> {
    let _management = state.storage_management.lock().await;
    ensure_no_active_generation(&state).await?;
    let selected = app
        .dialog()
        .file()
        .set_title("Restore Bottie local data")
        .add_filter(SQLITE_FILTER_NAME, SQLITE_EXTENSIONS)
        .blocking_pick_file();
    let Some(selected) = selected else {
        return Ok(cancelled_restore());
    };
    // The picker returned something that is not a file path, which says nothing about a backup's content (#332).
    let path = selected.into_path().map_err(|_| {
        StorageError::restore_not_started("the selected item is not a file on this computer")
    })?;
    let file_name = leaf_name(&path, "selected backup");
    let recovery_required = state.conversations.is_recovery_required();
    let preservation_detail = if recovery_required {
        "Bottie will preserve the damaged database files before replacement."
    } else {
        "A pre-restore safety copy will be created automatically."
    };
    let confirmed = app
        .dialog()
        .message(format!(
            "Restore {file_name}? This replaces the current Bottie conversations. \
             {preservation_detail}"
        ))
        .title("Restore Bottie local data")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            "Restore".into(),
            "Cancel".into(),
        ))
        .blocking_show();
    if !confirmed {
        return Ok(cancelled_restore());
    }
    let _idle = ensure_no_active_generation(&state).await?;
    let conversations = state.conversations.clone();
    let attachment_processing = state.attachment_processing.clone();
    let semantic_indexing = state.semantic_indexing.clone();
    let safety_path = conversations.restore_preservation_path()?;
    let restore_path = path.clone();
    let worker_safety_path = safety_path.clone();
    let worker = tauri::async_runtime::spawn_blocking(move || {
        let _processing_pause = attachment_processing.pause()?;
        let _semantic_pause = semantic_indexing.pause()?;
        let skipped = {
            // Scoped to the restore itself: a later panic must not pause a finished restore.
            let _unwinding = conversations.pause_if_unwinding(&worker_safety_path);
            conversations.restore_from(&restore_path, &worker_safety_path)?
        };
        Ok::<_, StorageError>((skipped, conversations.missing_content_files()))
    });
    let restore = match worker.await {
        Ok(restore) => restore,
        Err(panic) => {
            Err(restore_worker_panicked(&state, &panic, recovery_required, &safety_path).await)
        }
    };
    record_rollback_failure(&state, &restore, &safety_path).await;
    let pause_mismatch = record_recovery_pause_mismatch(&state).await;
    let (safety_copy_skipped, missing_files) =
        restore.map_err(|error| with_pause_mismatch(error, pause_mismatch))?;
    if let Some(detail) = skipped_files_detail(safety_copy_skipped) {
        record_diagnostic(
            &state.diagnostics,
            "warn",
            "Pre-restore safety copy saved without missing or damaged files",
            None,
            Some(&detail),
        )
        .await;
    }
    let missing_files = reported_missing_files(&state, missing_files).await;
    state.attachment_processing.wake();
    state.semantic_indexing.wake();
    Ok(restored(
        file_name,
        &safety_path,
        "Bottie preserved local data",
        missing_files,
        background_work_stopped(&state),
        safety_copy_skipped,
        // A finished restore never leaves the store paused, so any mismatch is a marker that stayed.
        pause_mismatch.is_some(),
    ))
}

#[tauri::command]
/// Restores the newest verified recovery point (an automatic snapshot, or an unfinished restore's safety copy) after
/// native confirmation.
pub(crate) async fn restore_latest_automatic_backup(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<RestoreOutcome, StorageError> {
    let _management = state.storage_management.lock().await;
    ensure_no_active_generation(&state).await?;
    let status = state.conversations.recovery_status()?;
    if status.latest_automatic_backup_at_ms.is_none() {
        // Looks again only to log why there is none (#326). One that is usable by now is offered after all.
        state.conversations.latest_recovery_point()?;
    }
    let confirmed = app
        .dialog()
        .message(
            "Restore the latest verified backup? Bottie will preserve the damaged database files first.",
        )
        .title("Recover Bottie local data")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            "Restore".into(),
            "Cancel".into(),
        ))
        .blocking_show();
    if !confirmed {
        return Ok(cancelled_restore());
    }
    let _idle = ensure_no_active_generation(&state).await?;
    let conversations = state.conversations.clone();
    let attachment_processing = state.attachment_processing.clone();
    let semantic_indexing = state.semantic_indexing.clone();
    let preservation = conversations.restore_preservation_path()?;
    let worker_preservation = preservation.clone();
    let worker = tauri::async_runtime::spawn_blocking(move || {
        let _processing_pause = attachment_processing.pause()?;
        let _semantic_pause = semantic_indexing.pause()?;
        conversations.restore_latest_automatic_backup(&worker_preservation)?;
        Ok::<_, StorageError>(conversations.missing_content_files())
    });
    let restore = match worker.await {
        Ok(restore) => restore,
        // This command only runs while the store needs recovery, which already keeps it paused.
        Err(panic) => Err(restore_worker_panicked(&state, &panic, true, &preservation).await),
    };
    record_rollback_failure(&state, &restore, &preservation).await;
    let pause_mismatch = record_recovery_pause_mismatch(&state).await;
    let missing_files = restore.map_err(|error| with_pause_mismatch(error, pause_mismatch))?;
    let missing_files = reported_missing_files(&state, missing_files).await;
    state.attachment_processing.wake();
    state.semantic_indexing.wake();
    Ok(restored(
        "latest verified backup".into(),
        &preservation,
        "Bottie preserved damaged data",
        missing_files,
        background_work_stopped(&state),
        // Recovery preserves the damaged files as they are, so nothing is left out of that copy.
        SkippedFiles::default(),
        pause_mismatch.is_some(),
    ))
}

/// Refuses a store replacement while any chat, Kastellan or image run could still write to the live store.
///
/// Hold the returned guard across the swap: new runs wait for it to drop, so none starts against the old store.
async fn ensure_no_active_generation(state: &AppState) -> Result<IdleGeneration<'_>, StorageError> {
    lock_idle_generation(&state.runs, &state.image_runs)
        .await
        .ok_or_else(StorageError::restore_while_active)
}

/// Handles a restore worker that panicked instead of returning (#275).
///
/// The worker's `pause_if_unwinding` guard already paused the store if the live data may have changed;
/// the error claims only what that state shows. `recovering` is whether this was already a corrupt-store
/// recovery, and `preservation` the safety copy or damaged-data folder.
async fn restore_worker_panicked(
    state: &AppState,
    panic: &tauri::Error,
    recovering: bool,
    preservation: &Path,
) -> StorageError {
    // Never the panic's own text: it can come from a dependency and name a file (#332).
    let detail = match panic {
        tauri::Error::JoinError(stopped) if stopped.is_cancelled() => {
            "The restore worker was cancelled."
        }
        _ => "The restore worker panicked.",
    };
    record_diagnostic(
        &state.diagnostics,
        "error",
        "Restore stopped unexpectedly",
        None,
        Some(detail),
    )
    .await;
    let preserved =
        std::fs::read_dir(preservation).is_ok_and(|mut entries| entries.next().is_some());
    panicked_restore_error(
        state.conversations.is_recovery_required(),
        recovering,
        preserved,
    )
}

/// Records an `error` diagnostic naming the copy that holds the user's data when a restore could not
/// put the live store back (#272, #276). Other results record nothing.
///
/// `preservation` is the pre-restore safety copy, or the damaged-data folder during recovery.
async fn record_rollback_failure<T>(
    state: &AppState,
    restore: &Result<T, StorageError>,
    preservation: &Path,
) {
    let detail = match restore {
        Err(error) if *error == StorageError::restore_rollback_failed() => {
            rollback_failed_detail(preservation)
        }
        Err(error) if *error == StorageError::recovery_rollback_failed() => {
            recovery_rollback_failed_detail(preservation)
        }
        _ => return,
    };
    record_diagnostic(
        &state.diagnostics,
        "error",
        "Restore failed and its rollback failed",
        None,
        Some(&detail),
    )
    .await;
}

/// Records a `warn` diagnostic when the in-memory recovery pause and its marker file disagree after a restore (#277),
/// and returns its detail for the restore result, since diagnostics do not survive the relaunch it warns about.
async fn record_recovery_pause_mismatch(state: &AppState) -> Option<&'static str> {
    let detail = recovery_pause_mismatch_detail(
        state.conversations.is_recovery_required(),
        state.conversations.recovery_pause_saved(),
    );
    if let Some(detail) = detail {
        record_diagnostic(
            &state.diagnostics,
            "warn",
            "Recovery state not saved",
            None,
            Some(detail),
        )
        .await;
    }
    detail
}

/// Whether a worker stopped, so the restored data's pending attachments and search index wait for a restart (#224).
///
/// Call after `wake()`, which also marks a worker it finds gone.
fn background_work_stopped(state: &AppState) -> bool {
    state.attachment_processing.is_stopped() || state.semantic_indexing.is_stopped()
}

/// Counts files the just-restored data lacks. The restore already succeeded, so a failed count is
/// `None` plus a `warn` diagnostic naming its error code and path-free cause rather than a failed restore (#228,
/// #230, #332).
async fn reported_missing_files(
    state: &AppState,
    counted: Result<usize, StorageError>,
) -> Option<usize> {
    match counted {
        Ok(count) => Some(count),
        Err(error) => {
            let detail = format!(
                "Bottie could not count attachment or image files missing from the restored data ({}).",
                error.log_text()
            );
            record_diagnostic(
                &state.diagnostics,
                "warn",
                "Restored data not fully checked",
                None,
                Some(&detail),
            )
            .await;
            None
        }
    }
}
