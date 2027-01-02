#![deny(missing_docs)]
//! Native application commands and lifecycle for Bottie's Tauri desktop shell.

mod atomic_file;
mod attachment_garbage_collector;
mod attachment_preview_protocol;
mod attachment_processor;
mod audio_commands;
mod command_types;
mod credential_endpoints;
mod credential_session;
mod credentials;
mod diagnostics;
mod generated_asset_preview_protocol;
mod generation;
mod generation_context;
mod generation_end;
mod generation_localmail_tools;
mod generation_run_start;
mod generation_tool_audit;
mod generation_tools;
mod generation_usage;
mod generation_web_tools;
mod held_keys;
mod image_generation;
mod inference;
mod kastellan;
mod local_audio_preferences;
mod local_image_commands;
mod local_image_worker;
mod localmail;
mod microphone;
mod provider_commands;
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
mod startup_tasks;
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
};

use attachment_processor::AttachmentProcessor;
use audio_commands::{
    arm_voice_reply, correct_microphone_transcript, discard_microphone_capture,
    end_voice_conversation, get_microphone_status, get_speech_status,
    get_voice_conversation_status, interrupt_voice_turn, list_microphone_input_devices,
    list_speech_voices, resume_voice_listening, select_microphone_input_device,
    select_speech_voice, speak_text, start_microphone_capture, start_voice_conversation,
    stop_microphone_capture, stop_speech,
};
use command_types::AppInfo;
use credential_endpoints::SettingsFile;
use credential_session::schedule_session_unlock;
use credentials::SystemCredentialStore;
use diagnostics::{DiagnosticEntry, Diagnostics, export_diagnostics};
use generation::start_chat;
use held_keys::{HeldKeyStore, providers_at_start};
use image_generation::{
    ImageGenerationRuns, LocalImageGenerator, cancel_image_generation, retry_image_generation,
    start_image_editing, start_image_generation,
};
use inference::ProviderError;
use kastellan::{
    correct_kastellan_task,
    settings::{get_kastellan_settings, test_kastellan_connection, update_kastellan_settings},
    start_kastellan_task, stop_kastellan_task,
};
use local_audio_preferences::LocalAudioPreferenceStore;
use local_image_commands::{
    cancel_local_image_acquisition, get_local_image_acquisition_status,
    get_local_image_availability, import_local_image_worker, start_local_image_acquisition,
};
use local_image_worker::acquisition_coordinator::LocalImageAcquisitionCoordinator;
use local_image_worker::availability_service::LocalImageAvailabilityService;
use localmail::{
    get_localmail_connection_status, open_email, probe_localmail_connection, search_email,
    test_localmail_connection, update_localmail_connection,
};
use microphone::MicrophoneController;
use provider_commands::{
    complete_first_run_setup, discover_models, get_provider_credential_status,
    get_provider_settings, remember_provider_selection, test_provider_connection,
    update_provider_credential, update_provider_settings, validate_qwen_image_configuration,
};
use provider_registry::ProviderSet;
use python_approval::{PythonApprovalController, decide_python_approval, get_python_approval};
use python_runtime::{PythonRuntimeState, initialize_python_runtime};
use run_cancellation::{ActiveRuns, cancel_chat};
use semantic_indexer::SemanticIndexer;
use speech::SpeechController;
use startup_tasks::{record_recovery_startup, record_unusable_settings, schedule_automatic_backup};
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
use tauri::{Manager, State};
use voice::{VoiceConversation, VoiceSpeech};
use web_search_commands::test_web_search_connection;

struct AppState {
    providers: tauri::async_runtime::RwLock<ProviderSet>,
    settings_file: SettingsFile,
    settings_reset: bool,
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
    /// Typed, so that the vault cannot take its place and give out a held key.
    credentials: Arc<HeldKeyStore>,
    conversations: ConversationStore,
    attachment_processing: AttachmentProcessor,
    semantic_indexing: SemanticIndexer,
    storage_management: tauri::async_runtime::Mutex<()>,
    local_image_availability: Arc<LocalImageAvailabilityService>,
    local_image_acquisition: Arc<LocalImageAcquisitionCoordinator>,
    local_image_generation: LocalImageGenerator,
}

#[tauri::command]
/// Returns the identity of the running native application, and whether its settings were lost.
fn app_info(state: State<'_, AppState>) -> AppInfo {
    AppInfo {
        name: "bottie",
        version: env!("CARGO_PKG_VERSION"),
        storage: "local",
        settings_reset: state.settings_reset,
    }
}

#[tauri::command]
/// Returns the bounded session diagnostic history.
async fn get_diagnostics(
    state: State<'_, AppState>,
) -> Result<Vec<DiagnosticEntry>, ProviderError> {
    Ok(state.diagnostics.lock().await.iter().cloned().collect())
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
                record_recovery_startup(conversations.clone(), diagnostics.clone());
            } else {
                schedule_automatic_backup(conversations.clone(), diagnostics.clone());
                attachment_processing.wake();
                semantic_indexing.wake();
            }
            let local_audio_preferences =
                LocalAudioPreferenceStore::load(local_audio_preferences_path);
            let remembered_microphone = local_audio_preferences.microphone_input_id();
            let remembered_voice = local_audio_preferences.speech_voice_id();
            let voice_speech = Arc::new(VoiceSpeech::new());
            let voice_conversation = Arc::new(VoiceConversation::new(voice_speech.clone()));
            let vault = Arc::new(SystemCredentialStore::default());
            schedule_session_unlock(vault.clone(), diagnostics.clone());
            let held_keys_path = app.path().app_config_dir()?.join("held-api-keys.json");
            let credentials = Arc::new(HeldKeyStore::open(vault, held_keys_path));
            let start = providers_at_start(&settings_path, &credentials);
            if let Some(detail) = start.problem {
                record_unusable_settings(detail, diagnostics.clone());
            }
            app.manage(AppState {
                providers: tauri::async_runtime::RwLock::new(start.providers),
                settings_file: SettingsFile::new(settings_path),
                settings_reset: start.reset,
                local_audio_preferences: Mutex::new(local_audio_preferences),
                localmail_config_path,
                microphone: MicrophoneController::new(
                    speech_model_cache_path,
                    remembered_microphone,
                    diagnostics.clone(),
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
