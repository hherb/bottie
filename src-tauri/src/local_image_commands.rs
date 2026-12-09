//! Tauri commands for the local image worker: availability, worker import and model acquisition.

use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

use crate::{
    AppState,
    local_image_worker::{
        acquisition_coordinator::{
            LocalImageAcquisitionApproval, LocalImageAcquisitionError, LocalImageAcquisitionStatus,
        },
        availability_service::{
            LocalImageAvailabilityMetadata, LocalImageServiceError, worker_import_is_eligible,
        },
        worker_cache::{WorkerCacheError, WorkerImportApproval},
    },
};

#[tauri::command]
/// Re-verifies the selected local-image installation off the WebView task and returns path-free metadata.
pub(crate) async fn get_local_image_availability(
    state: State<'_, AppState>,
) -> Result<LocalImageAvailabilityMetadata, LocalImageServiceError> {
    state.local_image_availability.inspect().await
}

/// Path-free outcome from selecting and importing one exact local-image worker bundle.
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LocalImageWorkerImportOutcome {
    /// Whether a native source folder was selected and promoted.
    imported: bool,
    /// Fresh readiness after cancellation or completed import.
    availability: LocalImageAvailabilityMetadata,
}

#[tauri::command]
/// Selects one native bundle folder and copies it only after exact explicit approval.
pub(crate) async fn import_local_image_worker(
    approval: WorkerImportApproval,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<LocalImageWorkerImportOutcome, WorkerCacheError> {
    if state.image_runs.is_active().await || state.local_image_acquisition.is_active() {
        return Err(WorkerCacheError::Busy);
    }
    let eligibility = state
        .local_image_availability
        .inspect()
        .await
        .map_err(|_| WorkerCacheError::Unavailable)?;
    if !worker_import_is_eligible(eligibility.availability) {
        return Err(WorkerCacheError::Unavailable);
    }
    let selected = app
        .dialog()
        .file()
        .set_title("Select the exact Bottie local image worker folder")
        .blocking_pick_folder();
    let Some(selected) = selected else {
        let availability = state
            .local_image_availability
            .inspect()
            .await
            .map_err(|_| WorkerCacheError::Storage)?;
        return Ok(LocalImageWorkerImportOutcome {
            imported: false,
            availability,
        });
    };
    let source_root = selected
        .into_path()
        .map_err(|_| WorkerCacheError::UnsafeLayout)?;
    if state.image_runs.is_active().await || state.local_image_acquisition.is_active() {
        return Err(WorkerCacheError::Busy);
    }
    state
        .local_image_availability
        .import_worker(source_root, approval)
        .await?;
    let availability = state
        .local_image_availability
        .inspect()
        .await
        .map_err(|_| WorkerCacheError::Storage)?;
    Ok(LocalImageWorkerImportOutcome {
        imported: true,
        availability,
    })
}

#[tauri::command]
/// Returns fresh path-free installation eligibility and exact resumable acquisition progress.
pub(crate) async fn get_local_image_acquisition_status(
    state: State<'_, AppState>,
) -> Result<LocalImageAcquisitionStatus, LocalImageAcquisitionError> {
    state.local_image_acquisition.status().await
}

#[tauri::command]
/// Starts one exact selected-package acquisition after explicit disclosure acknowledgement.
pub(crate) async fn start_local_image_acquisition(
    approval: LocalImageAcquisitionApproval,
    state: State<'_, AppState>,
) -> Result<LocalImageAcquisitionStatus, LocalImageAcquisitionError> {
    state.local_image_acquisition.clone().start(approval).await
}

#[tauri::command]
/// Cancels the active selected-package acquisition while retaining exact resumable progress.
pub(crate) fn cancel_local_image_acquisition(
    state: State<'_, AppState>,
) -> Result<LocalImageAcquisitionStatus, LocalImageAcquisitionError> {
    state.local_image_acquisition.cancel()
}
