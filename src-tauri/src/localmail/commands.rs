//! Narrow Tauri commands for Localmail trust, authentication, search, and inert email opening.

use std::time::Instant;

use tauri::State;

use crate::{
    AppState,
    credentials::{LOCALMAIL_CREDENTIAL_ID, draft_or_saved_credential},
    diagnostics::{record_diagnostic, sanitized},
    inference::ProviderError,
};

use super::*;
use super::{
    open::{OpenEmailRequest, OpenEmailResponse, open_email_native},
    search::{SearchEmailRequest, SearchEmailResponse, search_email_native},
};

#[tauri::command]
/// Returns secret-free Localmail connection and API key availability.
pub(crate) fn get_localmail_connection_status(
    state: State<'_, AppState>,
) -> Result<LocalmailConnectionStatus, ProviderError> {
    connection_status(&state.localmail_config_path, state.credentials.as_ref())
}

#[tauri::command]
/// Inspects one Localmail server identity and leaf certificate before user confirmation.
pub(crate) async fn probe_localmail_connection(
    draft: LocalmailProbeDraft,
    state: State<'_, AppState>,
) -> Result<LocalmailProbeResult, ProviderError> {
    let result = match inspect_server(&draft.origin).await {
        Ok(result) => result,
        Err(error) => {
            record_diagnostic(
                &state.diagnostics,
                "error",
                "Localmail certificate inspection failed",
                Some(LOCALMAIL_CREDENTIAL_ID),
                None,
            )
            .await;
            return Err(sanitized(error));
        }
    };
    record_diagnostic(
        &state.diagnostics,
        "info",
        "Localmail certificate inspected",
        Some(LOCALMAIL_CREDENTIAL_ID),
        Some("Awaiting explicit certificate trust confirmation"),
    )
    .await;
    Ok(result)
}

#[tauri::command]
/// Saves a confirmed Localmail connection and optional vault-only API key update.
pub(crate) async fn update_localmail_connection(
    update: LocalmailConnectionUpdate,
    state: State<'_, AppState>,
) -> Result<LocalmailConnectionStatus, ProviderError> {
    // Only for the diagnostic below, so a vault that cannot answer here does not stop the save.
    let key_expected = !update.remove_api_key
        && state
            .credentials
            .configured(LOCALMAIL_CREDENTIAL_ID)
            .unwrap_or(false);
    let status = match update_connection(
        &state.localmail_config_path,
        state.credentials.as_ref(),
        update,
    ) {
        Ok(status) => status,
        Err(error) => {
            record_diagnostic(
                &state.diagnostics,
                "error",
                "Localmail connection save failed",
                Some(LOCALMAIL_CREDENTIAL_ID),
                None,
            )
            .await;
            return Err(sanitized(error));
        }
    };
    record_diagnostic(
        &state.diagnostics,
        "info",
        "Localmail connection saved",
        Some(LOCALMAIL_CREDENTIAL_ID),
        Some(if status.credential_configured {
            "Certificate trust and vault credential are configured"
        } else if key_expected {
            "The origin changed or could not be read, so the API key saved for it was removed"
        } else {
            "Certificate trust is configured without an API key credential"
        }),
    )
    .await;
    Ok(status)
}

#[tauri::command]
/// Tests the pinned Localmail identity and optional API key authentication without reading email.
pub(crate) async fn test_localmail_connection(
    draft: LocalmailConnectionDraft,
    state: State<'_, AppState>,
) -> Result<LocalmailConnectionTest, ProviderError> {
    let started = Instant::now();
    let origin = normalize_origin(&draft.origin)?;
    let certificate_sha256 = normalize_certificate_sha256(&draft.certificate_sha256)?;
    // The saved key may only go to the exact saved origin and confirmed certificate pin. An
    // unreadable saved config only withholds the saved key; it must not block a typed-key test.
    let saved = load_config(&state.localmail_config_path).ok().flatten();
    let saved_target_matches = saved.as_ref().is_some_and(|saved| {
        saved.origin == origin && saved.certificate_sha256 == certificate_sha256
    });
    let token = draft_or_saved_credential(draft.api_key, saved_target_matches, || {
        state.credentials.get(LOCALMAIL_CREDENTIAL_ID)
    })?
    .map(|value| normalize_api_key(&value))
    .transpose()?;
    let (client, _) = build_client(CertificateMode::Pinned(certificate_sha256))?;
    let result = async {
        let version = get_json::<VersionResponse>(&client, endpoint(&origin, "v1/version")?, None)
            .await
            .and_then(validate_version)?;
        let authenticated_as = if let Some(token) = token.as_deref() {
            let whoami = get_json::<WhoamiResponse>(
                &client,
                endpoint(&origin, "v1/auth/whoami")?,
                Some(token),
            )
            .await?;
            if whoami.username.trim().is_empty()
                || whoami.username.chars().count() > MAX_USERNAME_LENGTH
            {
                return Err(ProviderError::malformed(
                    "Localmail returned an invalid authenticated identity.",
                    None,
                ));
            }
            Some(whoami.username)
        } else {
            None
        };
        Ok((version, authenticated_as))
    }
    .await;
    let (version, authenticated_as) = match result {
        Ok(result) => result,
        Err(error) => {
            record_diagnostic(
                &state.diagnostics,
                "error",
                "Localmail connection test failed",
                Some(LOCALMAIL_CREDENTIAL_ID),
                None,
            )
            .await;
            return Err(sanitized(error));
        }
    };
    record_diagnostic(
        &state.diagnostics,
        "info",
        "Localmail connection test completed",
        Some(LOCALMAIL_CREDENTIAL_ID),
        Some(if authenticated_as.is_some() {
            "Server identity and API key authentication verified"
        } else {
            "Server identity verified without API key authentication"
        }),
    )
    .await;
    Ok(LocalmailConnectionTest {
        origin,
        server_version: version.server_version,
        authenticated_as,
        elapsed_ms: started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64,
        message: if token.is_some() {
            "Localmail identity and API key authentication verified.".into()
        } else if saved.is_some() && !saved_target_matches {
            "Localmail identity verified; the saved API key is only sent to its saved server and \
             certificate, so enter it to verify authentication here."
                .into()
        } else {
            "Localmail identity verified; add an API key to verify authentication.".into()
        },
    })
}

#[tauri::command]
/// Searches the saved pinned Localmail archive and returns inert path-free summaries only.
pub(crate) async fn search_email(
    request: SearchEmailRequest,
    state: State<'_, AppState>,
) -> Result<SearchEmailResponse, ProviderError> {
    let result = search_email_native(
        &state.localmail_config_path,
        state.credentials.as_ref(),
        request,
    )
    .await;
    let response = match result {
        Ok(response) => response,
        Err(error) => {
            record_diagnostic(
                &state.diagnostics,
                "error",
                "Localmail email search failed",
                Some(LOCALMAIL_CREDENTIAL_ID),
                None,
            )
            .await;
            return Err(sanitized(error));
        }
    };
    record_diagnostic(
        &state.diagnostics,
        "info",
        "Localmail email search completed",
        Some(LOCALMAIL_CREDENTIAL_ID),
        Some("Bounded inert message summaries returned"),
    )
    .await;
    Ok(response)
}

#[tauri::command]
/// Opens one exact Localmail search result and returns bounded inert content only.
pub(crate) async fn open_email(
    request: OpenEmailRequest,
    state: State<'_, AppState>,
) -> Result<OpenEmailResponse, ProviderError> {
    let result = open_email_native(
        &state.localmail_config_path,
        state.credentials.as_ref(),
        request,
    )
    .await;
    let response = match result {
        Ok(response) => response,
        Err(error) => {
            record_diagnostic(
                &state.diagnostics,
                "error",
                "Localmail email open failed",
                Some(LOCALMAIL_CREDENTIAL_ID),
                None,
            )
            .await;
            return Err(sanitized(error));
        }
    };
    record_diagnostic(
        &state.diagnostics,
        "info",
        "Localmail email open completed",
        Some(LOCALMAIL_CREDENTIAL_ID),
        Some("Bounded inert message headers and body returned"),
    )
    .await;
    Ok(response)
}
