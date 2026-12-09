#![deny(missing_docs)]
//! Native application commands and lifecycle for Bottie's Tauri desktop shell.

mod attachment_garbage_collector;
mod attachment_preview_protocol;
mod attachment_processor;
mod command_types;
mod credential_session;
mod credentials;
mod diagnostics;
mod generated_asset_preview_protocol;
mod generation;
mod generation_context;
mod generation_localmail_tools;
mod generation_run_start;
mod generation_tool_audit;
mod generation_tools;
mod generation_usage;
mod generation_web_tools;
mod image_generation;
mod inference;
mod kastellan;
mod local_audio_preferences;
mod local_image_worker;
mod localmail;
mod microphone;
mod provider_registry;
mod python_approval;
mod python_audit;
mod python_execution;
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
mod python_process_transport;
mod python_runtime;
mod run_cancellation;
mod semantic_indexer;
mod semantic_model;
mod speech;
mod storage;
mod storage_commands;
mod stream_channel;
mod tool_contract;
mod tool_dispatch;
mod tool_loop;
mod tool_policy;
#[cfg(desktop)]
mod updater;
mod voice;
mod web_fetch;
mod web_policy;
pub mod web_search;
mod web_search_commands;
mod worker_env;
mod worker_pause;

#[cfg(test)]
mod generation_tools_tests;
#[cfg(test)]
mod local_image_acquisition_coordinator_tests;
#[cfg(test)]
mod local_image_worker_availability_service_tests;
#[cfg(test)]
mod local_image_worker_availability_tests;
#[cfg(test)]
mod local_image_worker_bundle_tests;
#[cfg(test)]
mod local_image_worker_cache_tests;
#[cfg(test)]
mod local_image_worker_manager_tests;
#[cfg(test)]
mod local_image_worker_model_acquisition_tests;
#[cfg(test)]
mod local_image_worker_model_cache_tests;
#[cfg(test)]
mod local_image_worker_model_download_tests;
#[cfg(test)]
mod local_image_worker_model_package_tests;
#[cfg(test)]
mod local_image_worker_package_catalog_tests;
#[cfg(test)]
mod local_image_worker_tests;
#[cfg(test)]
mod localmail_tool_tests;
#[cfg(test)]
mod python_approval_tests;
#[cfg(test)]
mod python_audit_tests;
#[cfg(test)]
mod python_execution_tests;
#[cfg(test)]
mod python_execution_transport_tests;
#[cfg(test)]
mod python_runtime_tests;
#[cfg(test)]
mod python_tool_tests;
#[cfg(test)]
mod security_policy_tests;
#[cfg(test)]
mod tool_contract_tests;
#[cfg(test)]
mod tool_dispatch_tests;
#[cfg(test)]
mod tool_loop_tests;
#[cfg(test)]
mod tool_policy_tests;
#[cfg(test)]
mod updater_tests;
#[cfg(test)]
mod web_policy_tests;

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Instant,
};

use attachment_processor::AttachmentProcessor;
use command_types::{
    AppInfo, ImageGenerationSetupDraft, ImageGenerationSetupStatus, ProviderConnectionDraft,
    ProviderConnectionTest, ProviderCredentialStatus, ProviderCredentialUpdate, ProviderSelection,
};
use credential_session::schedule_session_unlock;
use credentials::{
    CredentialStore, SystemCredentialStore, draft_or_saved_credential, missing_test_key,
    provider_credential_status, provider_credential_statuses,
};
use diagnostics::{DiagnosticEntry, Diagnostics, export_diagnostics, record_diagnostic, sanitized};
use generation::start_chat;
use image_generation::{
    DashScopeQwenImageProvider, ImageGenerationProvider, ImageGenerationRuns, LocalImageGenerator,
    QWEN_IMAGE_PROVIDER_ID, cancel_image_generation, retry_image_generation, start_image_editing,
    start_image_generation, validate_qwen_image_base_url,
};
use inference::{
    AnthropicProvider, InferenceProvider, ModelInfo, OllamaProvider, OmlxProvider, OpenAiProvider,
    ProviderError, ProviderSettings, load_provider_settings, persist_completed_first_run_setup,
    save_provider_settings, validate_remote_base_url,
};
use kastellan::{
    correct_kastellan_task,
    settings::{get_kastellan_settings, test_kastellan_connection, update_kastellan_settings},
    start_kastellan_task, stop_kastellan_task,
};
use local_audio_preferences::LocalAudioPreferenceStore;
use local_image_worker::acquisition_coordinator::{
    LocalImageAcquisitionApproval, LocalImageAcquisitionCoordinator, LocalImageAcquisitionError,
    LocalImageAcquisitionStatus,
};
use local_image_worker::availability_service::{
    LocalImageAvailabilityMetadata, LocalImageAvailabilityService, LocalImageServiceError,
    worker_import_is_eligible,
};
use local_image_worker::worker_cache::{WorkerCacheError, WorkerImportApproval};
use localmail::{
    get_localmail_connection_status, open_email, probe_localmail_connection, search_email,
    test_localmail_connection, update_localmail_connection,
};
use microphone::{
    MicrophoneController, MicrophoneDeviceCommandError, MicrophoneInputDeviceList,
    MicrophoneStatus, TranscriptCorrectionError,
};
use provider_registry::{ProviderSet, RoutedProvider, routed_provider};
use python_approval::{PythonApprovalController, decide_python_approval, get_python_approval};
use python_runtime::{PythonRuntimeState, initialize_python_runtime};
use run_cancellation::{ActiveRuns, cancel_all_chats, cancel_chat};
use semantic_indexer::SemanticIndexer;
use speech::{SpeechCommandError, SpeechController, SpeechStatus, SpeechVoice};
use storage::ConversationStore;
use storage_commands::{
    add_conversation_attachments, append_conversation_message, backup_conversation_store,
    branch_conversation_message, clear_last_open_conversation, create_conversation,
    delete_conversation, delete_generated_asset, export_conversation_batch_json,
    export_conversation_json, export_conversation_markdown, export_generated_asset,
    forget_conversation, get_conversation_retention_policy, get_semantic_index_progress,
    get_storage_recovery_status, ingest_attachments, list_conversations, load_conversation,
    load_last_open_conversation, open_generated_asset, rate_conversation_response,
    reindex_semantic_memory, remove_conversation_attachment,
    remove_conversation_message_attachment, rename_conversation, restore_conversation,
    restore_conversation_store, restore_latest_automatic_backup, search_conversations,
    select_conversation_branch, set_conversation_archived, set_conversation_memory_excluded,
    set_conversation_retention_period,
};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;
use voice::{VoiceCommandError, VoiceConversation, VoiceConversationStatus, VoiceSpeech};
use web_search_commands::test_web_search_connection;

struct AppState {
    providers: tauri::async_runtime::RwLock<ProviderSet>,
    settings_path: PathBuf,
    local_audio_preferences: Mutex<LocalAudioPreferenceStore>,
    localmail_config_path: PathBuf,
    microphone: MicrophoneController,
    speech: Arc<SpeechController>,
    voice_speech: Arc<VoiceSpeech>,
    voice_conversation: Arc<VoiceConversation>,
    python_approval: Arc<PythonApprovalController>,
    python_runtime: Option<PythonRuntimeState>,
    runs: ActiveRuns,
    image_runs: ImageGenerationRuns,
    voice_interaction: tauri::async_runtime::Mutex<()>,
    diagnostics: Diagnostics,
    credentials: Arc<dyn CredentialStore>,
    conversations: ConversationStore,
    attachment_processing: AttachmentProcessor,
    semantic_indexing: SemanticIndexer,
    storage_management: tauri::async_runtime::Mutex<()>,
    local_image_availability: Arc<LocalImageAvailabilityService>,
    local_image_acquisition: Arc<LocalImageAcquisitionCoordinator>,
    local_image_generation: LocalImageGenerator,
}

/// Starts the non-blocking startup staging sweep and rotation, recording only path-redacted session diagnostics.
fn schedule_automatic_backup(conversations: ConversationStore, diagnostics: Diagnostics) {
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

#[tauri::command]
/// Re-verifies the selected local-image installation off the WebView task and returns path-free metadata.
async fn get_local_image_availability(
    state: State<'_, AppState>,
) -> Result<LocalImageAvailabilityMetadata, LocalImageServiceError> {
    state.local_image_availability.inspect().await
}

/// Path-free outcome from selecting and importing one exact local-image worker bundle.
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct LocalImageWorkerImportOutcome {
    /// Whether a native source folder was selected and promoted.
    imported: bool,
    /// Fresh readiness after cancellation or completed import.
    availability: LocalImageAvailabilityMetadata,
}

#[tauri::command]
/// Selects one native bundle folder and copies it only after exact explicit approval.
async fn import_local_image_worker(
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
async fn get_local_image_acquisition_status(
    state: State<'_, AppState>,
) -> Result<LocalImageAcquisitionStatus, LocalImageAcquisitionError> {
    state.local_image_acquisition.status().await
}

#[tauri::command]
/// Starts one exact selected-package acquisition after explicit disclosure acknowledgement.
async fn start_local_image_acquisition(
    approval: LocalImageAcquisitionApproval,
    state: State<'_, AppState>,
) -> Result<LocalImageAcquisitionStatus, LocalImageAcquisitionError> {
    state.local_image_acquisition.clone().start(approval).await
}

#[tauri::command]
/// Cancels the active selected-package acquisition while retaining exact resumable progress.
fn cancel_local_image_acquisition(
    state: State<'_, AppState>,
) -> Result<LocalImageAcquisitionStatus, LocalImageAcquisitionError> {
    state.local_image_acquisition.cancel()
}

#[tauri::command]
/// Returns static identity information for the running native application.
fn app_info() -> AppInfo {
    AppInfo {
        name: "bottie",
        version: env!("CARGO_PKG_VERSION"),
        storage: "local",
    }
}

#[tauri::command]
/// Returns the active non-secret provider settings.
async fn get_provider_settings(
    state: State<'_, AppState>,
) -> Result<ProviderSettings, ProviderError> {
    Ok(state.providers.read().await.settings())
}

#[tauri::command]
/// Returns secret-free availability for each native provider credential.
async fn get_provider_credential_status(
    state: State<'_, AppState>,
) -> Result<Vec<ProviderCredentialStatus>, ProviderError> {
    provider_credential_statuses(state.credentials.as_ref())
}

#[tauri::command]
/// Stores or removes one native provider API key in the operating-system credential vault.
async fn update_provider_credential(
    update: ProviderCredentialUpdate,
    state: State<'_, AppState>,
) -> Result<ProviderCredentialStatus, ProviderError> {
    if update.remove {
        state.credentials.delete(&update.provider_id)?;
    } else if let Some(api_key) = update.api_key {
        state.credentials.set(&update.provider_id, &api_key)?;
    }
    let status = provider_credential_status(state.credentials.as_ref(), &update.provider_id)?;
    record_diagnostic(
        &state.diagnostics,
        "info",
        if status.configured {
            "Remote credential saved"
        } else {
            "Remote credential removed"
        },
        Some(&update.provider_id),
        Some("Credential material remained in the operating-system vault"),
    )
    .await;
    Ok(status)
}

#[tauri::command]
/// Validates the exact Qwen-Image-2.0 route and credential shape without provider I/O.
async fn validate_qwen_image_configuration(
    draft: ImageGenerationSetupDraft,
    state: State<'_, AppState>,
) -> Result<ImageGenerationSetupStatus, ProviderError> {
    let base_url = validate_qwen_image_base_url(&draft.base_url)?.to_string();
    let saved_target_matches =
        base_url == state.providers.read().await.settings().qwen_image_base_url;
    let api_key = draft_or_saved_credential(draft.api_key, saved_target_matches, || {
        state.credentials.get(QWEN_IMAGE_PROVIDER_ID)
    })?
    .ok_or_else(|| {
        missing_test_key(
            "Add a Model Studio API key to validate Qwen Image.",
            saved_target_matches,
        )
    })?;
    let provider = DashScopeQwenImageProvider::new(&base_url, api_key)?;
    let capabilities = provider.capabilities();
    let status = ImageGenerationSetupStatus {
        provider_id: capabilities.provider_id,
        model_id: capabilities.model_id,
        base_url,
        execution: capabilities.execution,
        generation: capabilities.generation,
        editing: capabilities.editing,
        max_outputs: capabilities.max_outputs,
        max_pixels: capabilities.max_pixels,
        message: "Qwen Image setup is structurally valid; no billed request was sent.",
    };
    record_diagnostic(
        &state.diagnostics,
        "info",
        "Qwen Image setup validated",
        Some(QWEN_IMAGE_PROVIDER_ID),
        Some("Exact Qwen-Image-2.0 checkpoint selected; no billed request sent"),
    )
    .await;
    Ok(status)
}

#[tauri::command]
/// Validates, persists, and activates provider settings.
async fn update_provider_settings(
    settings: ProviderSettings,
    state: State<'_, AppState>,
) -> Result<ProviderSettings, ProviderError> {
    let settings = settings.normalized()?;
    let providers = ProviderSet::from_settings(&settings)?;
    save_provider_settings(&state.settings_path, &settings)?;
    *state.providers.write().await = providers;
    record_diagnostic(
        &state.diagnostics,
        "info",
        "Provider settings saved",
        None,
        Some(concat!(
            "Non-secret provider routes, Web policy, and remembered tool preferences were updated; ",
            "no credentials stored",
        )),
    )
    .await;
    Ok(settings)
}

#[tauri::command]
/// Persists the last successfully selected provider and model pair.
async fn remember_provider_selection(
    selection: ProviderSelection,
    state: State<'_, AppState>,
) -> Result<ProviderSettings, ProviderError> {
    let mut settings = state.providers.read().await.settings();
    settings.last_provider_id = Some(selection.provider_id.clone());
    settings.last_model_id = Some(selection.model_id);
    let settings = settings.normalized()?;
    save_provider_settings(&state.settings_path, &settings)?;
    state.providers.write().await.settings = settings.clone();
    record_diagnostic(
        &state.diagnostics,
        "info",
        "Provider and model selection remembered",
        Some(&selection.provider_id),
        None,
    )
    .await;
    Ok(settings)
}

#[tauri::command]
/// Persists completion of the first-run provider and privacy disclosure.
async fn complete_first_run_setup(
    state: State<'_, AppState>,
) -> Result<ProviderSettings, ProviderError> {
    let settings = state.providers.read().await.settings();
    let settings = persist_completed_first_run_setup(&state.settings_path, settings)?;
    state.providers.write().await.settings = settings.clone();
    record_diagnostic(
        &state.diagnostics,
        "info",
        "First-run setup completed",
        settings.last_provider_id.as_deref(),
        Some("Provider route and privacy boundaries acknowledged; no credentials stored"),
    )
    .await;
    Ok(settings)
}

#[tauri::command]
/// Returns bounded native microphone state without samples or device identity.
fn get_microphone_status(state: State<'_, AppState>) -> MicrophoneStatus {
    state.microphone.status()
}

#[tauri::command]
/// Returns bounded opaque microphone choices without opening an input or exposing native identifiers.
fn list_microphone_input_devices(
    state: State<'_, AppState>,
) -> Result<MicrophoneInputDeviceList, MicrophoneDeviceCommandError> {
    let list = state.microphone.list_input_devices()?;
    state
        .local_audio_preferences
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remember_microphone(state.microphone.input_preference_token())
        .map_err(|_| MicrophoneDeviceCommandError::PreferenceSaveFailed)?;
    Ok(list)
}

#[tauri::command]
/// Selects and remembers one current opaque microphone token.
fn select_microphone_input_device(
    token: String,
    state: State<'_, AppState>,
) -> Result<MicrophoneInputDeviceList, MicrophoneDeviceCommandError> {
    let list = state.microphone.select_input_device(&token)?;
    state
        .local_audio_preferences
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remember_microphone(state.microphone.input_preference_token())
        .map_err(|_| MicrophoneDeviceCommandError::PreferenceSaveFailed)?;
    Ok(list)
}

#[tauri::command]
/// Interrupts Bottie's active output, then starts session-only capture after explicit user action.
async fn start_microphone_capture(
    state: State<'_, AppState>,
) -> Result<MicrophoneStatus, SpeechCommandError> {
    let _voice_guard = state.voice_interaction.lock().await;
    cancel_all_chats(&state.runs).await;
    state.image_runs.cancel_active().await;
    state.speech.stop_before_microphone_capture()?;
    state.speech.set_microphone_gate(true);
    Ok(state.microphone.start())
}

#[tauri::command]
/// Stops native capture while retaining only its bounded in-memory PCM buffer.
fn stop_microphone_capture(state: State<'_, AppState>) -> MicrophoneStatus {
    state.speech.set_microphone_gate(false);
    state.microphone.stop()
}

#[tauri::command]
/// Discards the current native PCM buffer without persisting or forwarding it.
fn discard_microphone_capture(state: State<'_, AppState>) -> MicrophoneStatus {
    state.speech.set_microphone_gate(false);
    state.microphone.discard()
}

#[tauri::command]
/// Replaces one final local transcript turn in bounded session-only native memory.
fn correct_microphone_transcript(
    turn_index: usize,
    text: String,
    state: State<'_, AppState>,
) -> Result<MicrophoneStatus, TranscriptCorrectionError> {
    state.microphone.correct_transcript(turn_index, &text)
}

#[tauri::command]
/// Returns current local speech state without utterance text or backend detail.
fn get_speech_status(state: State<'_, AppState>) -> SpeechStatus {
    state.speech.status()
}

#[tauri::command]
/// Lazily lists bounded local voices without device or filesystem identity.
fn list_speech_voices(state: State<'_, AppState>) -> Result<Vec<SpeechVoice>, SpeechCommandError> {
    let voices = state.speech.list_voices()?;
    state
        .local_audio_preferences
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remember_speech_voice(state.speech.selected_voice_preference())
        .map_err(|_| SpeechCommandError::PreferenceSaveFailed)?;
    Ok(voices)
}

#[tauri::command]
/// Selects and remembers one exact engine-provided voice through its opaque token.
fn select_speech_voice(
    voice_id: String,
    state: State<'_, AppState>,
) -> Result<SpeechStatus, SpeechCommandError> {
    let status = state.speech.select_voice(&voice_id)?;
    state
        .local_audio_preferences
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remember_speech_voice(state.speech.selected_voice_preference())
        .map_err(|_| SpeechCommandError::PreferenceSaveFailed)?;
    Ok(status)
}

#[tauri::command]
/// Plays one bounded text payload through the selected local voice after explicit user action.
async fn speak_text(
    text: String,
    state: State<'_, AppState>,
) -> Result<SpeechStatus, SpeechCommandError> {
    let _voice_guard = state.voice_interaction.lock().await;
    if state.microphone.is_capturing() {
        return Err(SpeechCommandError::MicrophoneActive);
    }
    state.speech.set_microphone_gate(false);
    state.speech.speak(&text)
}

#[tauri::command]
/// Stops only Bottie's current local speech playback.
fn stop_speech(state: State<'_, AppState>) -> SpeechStatus {
    state.speech.stop()
}

#[tauri::command]
/// Starts the one hands-free conversation session over the selected input.
async fn start_voice_conversation(
    state: State<'_, AppState>,
) -> Result<VoiceConversationStatus, VoiceCommandError> {
    let _voice_guard = state.voice_interaction.lock().await;
    cancel_all_chats(&state.runs).await;
    state.image_runs.cancel_active().await;
    state.speech.stop_before_microphone_capture()?;
    state.speech.set_microphone_gate(true);
    state.voice_conversation.started();
    state.microphone.start_conversation();
    if state.microphone.failed() {
        state.voice_conversation.ended();
        state.speech.set_microphone_gate(false);
        return Err(VoiceCommandError::MicrophoneFailed);
    }
    Ok(voice_conversation_status(&state))
}

#[tauri::command]
/// Re-opens conversation capture after a spoken reply drained.
async fn resume_voice_listening(
    state: State<'_, AppState>,
) -> Result<VoiceConversationStatus, VoiceCommandError> {
    if !state.voice_conversation.is_active() {
        return Err(VoiceCommandError::NotActive);
    }
    if matches!(
        state.voice_conversation.speech_progress(),
        Some(crate::speech::streaming::SessionProgress::Buffering)
            | Some(crate::speech::streaming::SessionProgress::Speaking)
    ) {
        // Reopening capture now would both cut the reply off and let it speak over the microphone.
        return Err(VoiceCommandError::SpeechActive);
    }
    let _voice_guard = state.voice_interaction.lock().await;
    state.speech.stop_before_microphone_capture()?;
    state.speech.set_microphone_gate(true);
    state.microphone.start_conversation();
    if state.microphone.failed() {
        state.voice_conversation.ended();
        state.speech.set_microphone_gate(false);
        return Err(VoiceCommandError::MicrophoneFailed);
    }
    state.voice_conversation.listening();
    Ok(voice_conversation_status(&state))
}

#[tauri::command]
/// Marks the reply about to be submitted as spoken by the active conversation session.
fn arm_voice_reply(
    state: State<'_, AppState>,
) -> Result<VoiceConversationStatus, VoiceCommandError> {
    if state.microphone.is_capturing() {
        return Err(VoiceCommandError::CaptureActive);
    }
    state.voice_conversation.arm_reply()?;
    // The turn's capture is closed, so streamed chunks may speak again.
    state.speech.set_microphone_gate(false);
    Ok(voice_conversation_status(&state))
}

#[tauri::command]
/// Stops playback and generation, then returns to listening.
async fn interrupt_voice_turn(
    state: State<'_, AppState>,
) -> Result<VoiceConversationStatus, VoiceCommandError> {
    if !state.voice_conversation.is_active() {
        return Err(VoiceCommandError::NotActive);
    }
    let _voice_guard = state.voice_interaction.lock().await;
    // Cancel the reply before touching the engine, so a failed engine stop cannot leave the reply running.
    cancel_all_chats(&state.runs).await;
    state.voice_conversation.interrupted();
    if let Err(error) = state.speech.stop_before_microphone_capture() {
        // Without a stopped engine capture cannot reopen; ending is the only state the page can recover from.
        state.voice_conversation.ended();
        return Err(error.into());
    }
    state.speech.set_microphone_gate(true);
    state.microphone.start_conversation();
    if state.microphone.failed() {
        state.voice_conversation.ended();
        state.speech.set_microphone_gate(false);
        return Err(VoiceCommandError::MicrophoneFailed);
    }
    Ok(voice_conversation_status(&state))
}

#[tauri::command]
/// Ends the conversation session, stops playback, and cancels the active generation.
async fn end_voice_conversation(
    state: State<'_, AppState>,
) -> Result<VoiceConversationStatus, VoiceCommandError> {
    let _voice_guard = state.voice_interaction.lock().await;
    let _ = state.speech.stop();
    cancel_all_chats(&state.runs).await;
    let _ = state.microphone.stop();
    state.speech.set_microphone_gate(false);
    state.voice_conversation.ended();
    Ok(voice_conversation_status(&state))
}

#[tauri::command]
/// Returns the path-free conversation phase without observing or changing audio state.
fn get_voice_conversation_status(state: State<'_, AppState>) -> VoiceConversationStatus {
    voice_conversation_status(&state)
}

fn voice_conversation_status(state: &AppState) -> VoiceConversationStatus {
    state
        .voice_conversation
        .status(state.microphone.endpoint_reason())
}

#[tauri::command]
/// Tests a draft provider endpoint without changing active settings.
async fn test_provider_connection(
    draft: ProviderConnectionDraft,
    state: State<'_, AppState>,
) -> Result<ProviderConnectionTest, ProviderError> {
    let started = Instant::now();
    let saved = state.providers.read().await.settings();
    let (provider_name, base_url, provider) = match draft.provider_id.as_str() {
        "omlx" => {
            let provider = OmlxProvider::with_base_url(&draft.base_url)?;
            let base_url = provider.base_url().to_owned();
            ("oMLX", base_url, RoutedProvider::Omlx(provider))
        }
        "ollama" => {
            let provider = OllamaProvider::with_base_url(&draft.base_url)?;
            let base_url = provider.base_url().to_owned();
            ("Ollama", base_url, RoutedProvider::Ollama(provider))
        }
        "openai" => {
            let saved_target_matches =
                validate_remote_base_url("OpenAI-compatible", &draft.base_url)?.as_str()
                    == saved.openai_base_url;
            let key = draft_or_saved_credential(draft.api_key, saved_target_matches, || {
                state.credentials.get("openai")
            })?
            .ok_or_else(|| {
                missing_test_key(
                    "Enter an OpenAI-compatible API key to test.",
                    saved_target_matches,
                )
            })?;
            let provider = OpenAiProvider::new(&draft.base_url, key)?;
            let base_url = provider.base_url().to_owned();
            (
                "OpenAI-compatible",
                base_url,
                RoutedProvider::OpenAi(provider),
            )
        }
        "anthropic" => {
            let saved_target_matches =
                validate_remote_base_url("Anthropic-compatible", &draft.base_url)?.as_str()
                    == saved.anthropic_base_url;
            let key = draft_or_saved_credential(draft.api_key, saved_target_matches, || {
                state.credentials.get("anthropic")
            })?
            .ok_or_else(|| {
                missing_test_key(
                    "Enter an Anthropic-compatible API key to test.",
                    saved_target_matches,
                )
            })?;
            let provider = AnthropicProvider::new(&draft.base_url, key)?;
            let base_url = provider.base_url().to_owned();
            (
                "Anthropic-compatible",
                base_url,
                RoutedProvider::Anthropic(provider),
            )
        }
        _ => {
            return Err(ProviderError::invalid_request(
                "Choose a supported provider to test.",
            ));
        }
    };
    let models = match provider.discover_models().await {
        Ok(models) => models,
        Err(error) => {
            let error = sanitized(error);
            record_diagnostic(
                &state.diagnostics,
                "warn",
                "Provider connection test failed",
                Some(&draft.provider_id),
                error.diagnostic.as_deref().or(Some(&error.message)),
            )
            .await;
            return Err(error);
        }
    };
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let message = format!(
        "Connected to {provider_name}; found {} model{}.",
        models.len(),
        if models.len() == 1 { "" } else { "s" }
    );
    record_diagnostic(
        &state.diagnostics,
        "info",
        "Provider connection tested",
        Some(&draft.provider_id),
        Some(&format!("{} models in {elapsed_ms} ms", models.len())),
    )
    .await;
    Ok(ProviderConnectionTest {
        provider_id: draft.provider_id,
        base_url,
        model_count: models.len(),
        elapsed_ms,
        message,
    })
}

#[tauri::command]
/// Returns the bounded session diagnostic history.
async fn get_diagnostics(
    state: State<'_, AppState>,
) -> Result<Vec<DiagnosticEntry>, ProviderError> {
    Ok(state.diagnostics.lock().await.iter().cloned().collect())
}

#[tauri::command]
/// Discovers models for one provider, or both local providers when no identity is supplied.
async fn discover_models(
    provider_id: Option<String>,
    state: State<'_, AppState>,
) -> Result<Vec<ModelInfo>, ProviderError> {
    let providers = state.providers.read().await.clone();
    if let Some(provider_id) = provider_id {
        let provider = routed_provider(&provider_id, &providers, state.credentials.as_ref())?;
        let result = provider.discover_models().await.map_err(sanitized);
        match result {
            Ok(mut models) => {
                models.sort_by(|left, right| left.display_name.cmp(&right.display_name));
                record_diagnostic(
                    &state.diagnostics,
                    "info",
                    "Provider models refreshed",
                    Some(&provider_id),
                    Some(&format!("{} streaming text models", models.len())),
                )
                .await;
                return Ok(models);
            }
            Err(error) => {
                record_diagnostic(
                    &state.diagnostics,
                    "warn",
                    "Provider model refresh failed",
                    Some(&provider_id),
                    error.diagnostic.as_deref().or(Some(&error.message)),
                )
                .await;
                return Err(error);
            }
        }
    }
    let (omlx, ollama) = futures_util::future::join(
        providers.omlx.discover_models(),
        providers.ollama.discover_models(),
    )
    .await;
    let mut models = Vec::new();
    let mut errors = Vec::new();
    match omlx {
        Ok(mut discovered) => models.append(&mut discovered),
        Err(error) => errors.push(format!("oMLX: {}", error.message)),
    }
    match ollama {
        Ok(mut discovered) => models.append(&mut discovered),
        Err(error) => errors.push(format!("Ollama: {}", error.message)),
    }
    models.sort_by(|left, right| {
        left.provider_name
            .cmp(&right.provider_name)
            .then(left.display_name.cmp(&right.display_name))
    });
    if models.is_empty() {
        let error = ProviderError::unavailable(
            "No local inference provider is available. Start oMLX or Ollama and try again.",
            (!errors.is_empty()).then(|| errors.join("; ")),
        );
        record_diagnostic(
            &state.diagnostics,
            "warn",
            "Provider discovery failed",
            None,
            error.diagnostic.as_deref(),
        )
        .await;
        Err(sanitized(error))
    } else {
        record_diagnostic(
            &state.diagnostics,
            "info",
            "Provider discovery completed",
            None,
            Some(&format!("{} streaming text models", models.len())),
        )
        .await;
        Ok(models)
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
/// Builds and runs the native Bottie application.
pub fn run() {
    tauri::Builder::default()
        .register_uri_scheme_protocol("bottie-generated-asset", |context, request| {
            if context.webview_label() != "main" {
                return tauri::http::Response::builder()
                    .status(tauri::http::StatusCode::NOT_FOUND)
                    .body(Vec::new())
                    .expect("static generated preview response should build");
            }
            let state = context.app_handle().state::<AppState>();
            generated_asset_preview_protocol::response(&state.conversations, &request)
        })
        .register_uri_scheme_protocol("bottie-attachment", |context, request| {
            if context.webview_label() != "main" {
                return tauri::http::Response::builder()
                    .status(tauri::http::StatusCode::NOT_FOUND)
                    .body(Vec::new())
                    .expect("static preview response should build");
            }
            let state = context.app_handle().state::<AppState>();
            attachment_preview_protocol::response(&state.conversations, &request)
        })
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            #[cfg(desktop)]
            {
                app.handle()
                    .plugin(tauri_plugin_updater::Builder::new().build())?;
                app.manage(updater::UpdaterState::default());
            }
            let settings_path = app.path().app_config_dir()?.join("providers.json");
            let local_audio_preferences_path =
                app.path().app_config_dir()?.join("local-audio.json");
            let localmail_config_path = app.path().app_config_dir()?.join("localmail.json");
            let database_path = app.path().app_data_dir()?.join("bottie.sqlite3");
            let embedding_cache_path = app.path().app_data_dir()?.join("embedding-models");
            let speech_model_cache_path = app.path().app_data_dir()?.join("speech-models");
            let local_image_availability = Arc::new(
                LocalImageAvailabilityService::new(app.path().app_data_dir()?)
                    .map_err(|_| std::io::Error::other("local image availability setup failed"))?,
            );
            let local_image_acquisition = Arc::new(
                LocalImageAcquisitionCoordinator::new(
                    local_image_availability.clone(),
                    app.handle().clone(),
                )
                .map_err(|_| std::io::Error::other("local image acquisition setup failed"))?,
            );
            let python_runtime = initialize_python_runtime(app)
                .map_err(|error| std::io::Error::other(error.message()))?;
            let startup = ConversationStore::initialize_for_app(database_path)
                .map_err(|error| std::io::Error::other(error.message))?;
            let diagnostics = Diagnostics::default();
            let conversations = startup.store;
            let local_image_generation =
                LocalImageGenerator::new(conversations.generated_asset_temporary_directory())
                    .map_err(|_| std::io::Error::other("local image execution setup failed"))?;
            if !startup.recovery_required {
                attachment_garbage_collector::collect_at_startup(
                    &conversations,
                    diagnostics.clone(),
                );
            }
            let semantic_indexing = SemanticIndexer::start(
                embedding_cache_path,
                conversations.clone(),
                diagnostics.clone(),
            );
            let attachment_processing = AttachmentProcessor::start(
                app.handle().clone(),
                conversations.clone(),
                diagnostics.clone(),
                semantic_indexing.clone(),
            );
            if startup.recovery_required {
                let recovery_diagnostics = diagnostics.clone();
                let recovery_conversations = conversations.clone();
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
                    let (folder_warning, copy_warning) =
                        tauri::async_runtime::spawn_blocking(move || {
                            (
                                recovery_conversations.automatic_backup_folder_warning(),
                                recovery_conversations.interrupted_restore_copy_warning(),
                            )
                        })
                        .await
                        .unwrap_or((None, Some("its safety copy could not be checked")));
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
            } else {
                schedule_automatic_backup(conversations.clone(), diagnostics.clone());
                attachment_processing.wake();
                semantic_indexing.wake();
            }
            let settings = load_provider_settings(&settings_path).unwrap_or_default();
            let local_audio_preferences =
                LocalAudioPreferenceStore::load(local_audio_preferences_path);
            let remembered_microphone = local_audio_preferences.microphone_input_id();
            let remembered_voice = local_audio_preferences.speech_voice_id();
            let providers = ProviderSet::from_settings(&settings).unwrap_or_else(|_| ProviderSet {
                omlx: OmlxProvider::new().expect("the built-in oMLX configuration must be valid"),
                ollama: OllamaProvider::new()
                    .expect("the built-in Ollama configuration must be valid"),
                settings: ProviderSettings::default(),
            });
            let voice_speech = Arc::new(VoiceSpeech::new());
            let voice_conversation = Arc::new(VoiceConversation::new(voice_speech.clone()));
            let credentials = Arc::new(SystemCredentialStore::default());
            schedule_session_unlock(credentials.clone(), diagnostics.clone());
            app.manage(AppState {
                providers: tauri::async_runtime::RwLock::new(providers),
                settings_path,
                local_audio_preferences: Mutex::new(local_audio_preferences),
                localmail_config_path,
                microphone: MicrophoneController::new(
                    speech_model_cache_path,
                    remembered_microphone,
                ),
                speech: Arc::new(SpeechController::with_local_runtime(
                    remembered_voice,
                    app.path().app_data_dir()?,
                )),
                voice_speech: voice_speech.clone(),
                voice_conversation,
                python_approval: Arc::new(PythonApprovalController::with_publisher(
                    app.handle().clone(),
                )),
                python_runtime,
                runs: Arc::new(tauri::async_runtime::Mutex::new(HashMap::new())),
                image_runs: ImageGenerationRuns::default(),
                voice_interaction: tauri::async_runtime::Mutex::new(()),
                diagnostics,
                credentials,
                conversations,
                attachment_processing,
                semantic_indexing,
                storage_management: tauri::async_runtime::Mutex::new(()),
                local_image_availability,
                local_image_acquisition,
                local_image_generation,
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            app_info,
            get_provider_settings,
            get_provider_credential_status,
            update_provider_credential,
            validate_qwen_image_configuration,
            start_image_editing,
            start_image_generation,
            retry_image_generation,
            cancel_image_generation,
            update_provider_settings,
            remember_provider_selection,
            complete_first_run_setup,
            get_local_image_availability,
            import_local_image_worker,
            get_local_image_acquisition_status,
            start_local_image_acquisition,
            cancel_local_image_acquisition,
            get_microphone_status,
            list_microphone_input_devices,
            select_microphone_input_device,
            start_microphone_capture,
            stop_microphone_capture,
            discard_microphone_capture,
            correct_microphone_transcript,
            get_speech_status,
            list_speech_voices,
            select_speech_voice,
            speak_text,
            stop_speech,
            start_voice_conversation,
            resume_voice_listening,
            arm_voice_reply,
            interrupt_voice_turn,
            end_voice_conversation,
            get_voice_conversation_status,
            get_python_approval,
            decide_python_approval,
            test_provider_connection,
            test_web_search_connection,
            get_localmail_connection_status,
            probe_localmail_connection,
            test_localmail_connection,
            update_localmail_connection,
            search_email,
            open_email,
            get_diagnostics,
            export_diagnostics,
            get_storage_recovery_status,
            get_conversation_retention_policy,
            get_semantic_index_progress,
            reindex_semantic_memory,
            ingest_attachments,
            list_conversations,
            search_conversations,
            create_conversation,
            load_conversation,
            export_conversation_markdown,
            export_conversation_json,
            export_conversation_batch_json,
            open_generated_asset,
            export_generated_asset,
            delete_generated_asset,
            backup_conversation_store,
            restore_conversation_store,
            restore_latest_automatic_backup,
            load_last_open_conversation,
            clear_last_open_conversation,
            append_conversation_message,
            add_conversation_attachments,
            remove_conversation_attachment,
            remove_conversation_message_attachment,
            branch_conversation_message,
            select_conversation_branch,
            rate_conversation_response,
            rename_conversation,
            set_conversation_archived,
            set_conversation_memory_excluded,
            set_conversation_retention_period,
            delete_conversation,
            restore_conversation,
            forget_conversation,
            discover_models,
            start_chat,
            start_kastellan_task,
            stop_kastellan_task,
            correct_kastellan_task,
            get_kastellan_settings,
            update_kastellan_settings,
            test_kastellan_connection,
            cancel_chat,
            #[cfg(desktop)]
            updater::check_for_update,
            #[cfg(desktop)]
            updater::install_update,
            #[cfg(desktop)]
            updater::cancel_update_operation
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
