//! The last step of a chat run: decide how it ended, store that, then tell the WebView and the diagnostics.

use futures_util::future::Aborted;
use tauri::ipc::Channel;

use crate::{
    diagnostics::{Diagnostics, record_diagnostic, sanitized},
    inference::{ProviderError, StreamEvent, Usage},
    storage::{ConversationStore, ProviderRunState, StorageError, StoredUsage},
};

#[cfg(test)]
mod tests;

/// How one generation ended, before it is stored.
#[derive(Debug, PartialEq)]
pub(crate) enum RunEnd {
    /// The whole answer arrived.
    Completed(Option<Usage>),
    /// The provider, a tool or the store failed.
    Failed(ProviderError),
    /// The user or a voice capture stopped the run.
    Cancelled,
}

/// Reads the end of a run from its task's result; `stopped` says whether Stop was requested.
///
/// Stop raises the tool-loop signal and then aborts the task. A tool that sees the signal first returns an error, so an
/// error after Stop is the stop itself and no failure (#352). An answer that was already whole stays complete.
pub(crate) fn run_end(
    result: Result<Result<Option<Usage>, ProviderError>, Aborted>,
    stopped: bool,
) -> RunEnd {
    match result {
        Ok(Ok(usage)) => RunEnd::Completed(usage),
        Err(Aborted) => RunEnd::Cancelled,
        Ok(Err(_)) if stopped => RunEnd::Cancelled,
        Ok(Err(error)) => RunEnd::Failed(error),
    }
}

/// Stores the end of a run first, then sends it to the WebView and records a diagnostic.
pub(crate) async fn record_run_end(
    end: RunEnd,
    provider_id: &str,
    run_id: &str,
    conversations: &ConversationStore,
    diagnostics: &Diagnostics,
    on_event: &Channel<StreamEvent>,
) {
    match end {
        RunEnd::Completed(usage) => {
            let event = match finish_provider_run(
                conversations,
                run_id,
                ProviderRunState::Completed,
                None,
                usage.clone(),
            ) {
                Ok(()) => StreamEvent::Completed {
                    run_id: run_id.into(),
                    usage,
                },
                Err(error) => StreamEvent::Failed {
                    run_id: run_id.into(),
                    error,
                },
            };
            let _ = on_event.send(event);
            record_diagnostic(
                diagnostics,
                "info",
                "Generation completed",
                Some(provider_id),
                Some(&format!("run {run_id}")),
            )
            .await;
        }
        RunEnd::Failed(error) => {
            let error = sanitized(error);
            let event_error = finish_provider_run(
                conversations,
                run_id,
                ProviderRunState::Failed,
                Some(error.code.as_str()),
                None,
            )
            .err()
            .unwrap_or_else(|| error.clone());
            let _ = on_event.send(StreamEvent::Failed {
                run_id: run_id.into(),
                error: event_error,
            });
            record_diagnostic(
                diagnostics,
                "error",
                "Generation failed",
                Some(provider_id),
                error.diagnostic.as_deref().or(Some(&error.message)),
            )
            .await;
        }
        RunEnd::Cancelled => {
            let event = match finish_provider_run(
                conversations,
                run_id,
                ProviderRunState::Cancelled,
                None,
                None,
            ) {
                Ok(()) => StreamEvent::Cancelled {
                    run_id: run_id.into(),
                },
                Err(error) => StreamEvent::Failed {
                    run_id: run_id.into(),
                    error,
                },
            };
            let _ = on_event.send(event);
            record_diagnostic(
                diagnostics,
                "info",
                "Generation cancelled",
                Some(provider_id),
                Some(&format!("run {run_id}")),
            )
            .await;
        }
    }
}

/// Persists a terminal provider outcome before it is exposed to the WebView.
pub(crate) fn finish_provider_run(
    conversations: &ConversationStore,
    run_id: &str,
    state: ProviderRunState,
    error_code: Option<&str>,
    usage: Option<Usage>,
) -> Result<(), ProviderError> {
    conversations
        .finish_provider_run(
            run_id,
            state,
            error_code,
            usage.map(|usage| StoredUsage {
                input_tokens: usage.input_tokens,
                output_tokens: usage.output_tokens,
                cost_usd: usage.cost_usd,
            }),
        )
        .map_err(provider_run_storage_error)
}

/// Maps secret-free storage failures into the existing provider error surface.
pub(crate) fn provider_run_storage_error(error: StorageError) -> ProviderError {
    match error.code {
        "invalid_request" | "not_found" => ProviderError::invalid_request(error.message),
        _ => ProviderError::internal(error.message, None),
    }
}
