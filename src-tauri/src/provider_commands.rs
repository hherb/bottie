//! Tauri commands for provider settings, credentials, Qwen Image setup validation, first-run completion, connection
//! tests and model discovery.

use std::time::Instant;

use tauri::State;

use crate::{
    AppState,
    command_types::{
        ImageGenerationSetupDraft, ImageGenerationSetupStatus, ProviderConnectionDraft,
        ProviderConnectionTest, ProviderCredentialStatus, ProviderCredentialUpdate,
        ProviderSelection,
    },
    credential_endpoints::{change_provider_settings, replace_provider_settings},
    credentials::{
        CredentialStore, draft_or_saved_credential, missing_test_key, provider_credential_status,
        provider_credential_statuses,
    },
    diagnostics::{record_diagnostic, sanitized, with_cause},
    image_generation::{
        DashScopeQwenImageProvider, ImageGenerationProvider, QWEN_IMAGE_PROVIDER_ID,
        validate_qwen_image_base_url,
    },
    inference::{
        AnthropicProvider, InferenceProvider, ModelInfo, OllamaProvider, OmlxProvider,
        OpenAiProvider, ProviderError, ProviderSettings, persist_completed_first_run_setup,
        save_provider_settings, validate_remote_base_url,
    },
    provider_registry::{RoutedProvider, routed_provider},
};

#[tauri::command]
/// Returns the active non-secret provider settings.
pub(crate) async fn get_provider_settings(
    state: State<'_, AppState>,
) -> Result<ProviderSettings, ProviderError> {
    Ok(state.providers.read().await.settings())
}

#[tauri::command]
/// Returns secret-free availability for each native provider credential.
pub(crate) async fn get_provider_credential_status(
    state: State<'_, AppState>,
) -> Result<Vec<ProviderCredentialStatus>, ProviderError> {
    provider_credential_statuses(state.credentials.as_ref())
}

#[tauri::command]
/// Stores or removes one native provider API key in the operating-system credential vault.
pub(crate) async fn update_provider_credential(
    update: ProviderCredentialUpdate,
    state: State<'_, AppState>,
) -> Result<ProviderCredentialStatus, ProviderError> {
    let changed = if update.remove {
        state.credentials.delete(&update.provider_id)
    } else if let Some(api_key) = update.api_key {
        state.credentials.set(&update.provider_id, &api_key)
    } else {
        Ok(())
    };
    if let Err(error) = changed {
        record_diagnostic(
            &state.diagnostics,
            "error",
            "Remote credential change failed",
            Some(&update.provider_id),
            Some(&with_cause(&error)),
        )
        .await;
        return Err(error);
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
pub(crate) async fn validate_qwen_image_configuration(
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
pub(crate) async fn update_provider_settings(
    settings: ProviderSettings,
    state: State<'_, AppState>,
) -> Result<ProviderSettings, ProviderError> {
    let settings = settings.normalized()?;
    let removed_keys = match replace_provider_settings(
        &state.settings_file,
        state.credentials.as_ref(),
        &state.providers,
        &settings,
    )
    .await
    {
        Ok(removed_keys) => removed_keys,
        Err(error) => {
            record_diagnostic(
                &state.diagnostics,
                "error",
                "Provider settings save failed",
                None,
                Some(&with_cause(&error)),
            )
            .await;
            return Err(error);
        }
    };
    for provider_id in removed_keys {
        record_diagnostic(
            &state.diagnostics,
            "info",
            "Remote credential removed",
            Some(provider_id),
            Some("The endpoint changed, so its saved key was removed"),
        )
        .await;
    }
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
pub(crate) async fn remember_provider_selection(
    selection: ProviderSelection,
    state: State<'_, AppState>,
) -> Result<ProviderSettings, ProviderError> {
    let provider_id = selection.provider_id.clone();
    let settings = change_provider_settings(
        &state.settings_file,
        &state.providers,
        |path, mut settings| {
            settings.last_provider_id = Some(selection.provider_id);
            settings.last_model_id = Some(selection.model_id);
            let settings = settings.normalized()?;
            save_provider_settings(path, &settings)?;
            Ok(settings)
        },
    )
    .await?;
    record_diagnostic(
        &state.diagnostics,
        "info",
        "Provider and model selection remembered",
        Some(&provider_id),
        None,
    )
    .await;
    Ok(settings)
}

#[tauri::command]
/// Persists completion of the first-run provider and privacy disclosure.
pub(crate) async fn complete_first_run_setup(
    state: State<'_, AppState>,
) -> Result<ProviderSettings, ProviderError> {
    let settings = change_provider_settings(
        &state.settings_file,
        &state.providers,
        persist_completed_first_run_setup,
    )
    .await?;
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
/// Tests a draft provider endpoint without changing active settings.
pub(crate) async fn test_provider_connection(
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
/// Discovers models for one provider, or both local providers when no identity is supplied.
pub(crate) async fn discover_models(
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
