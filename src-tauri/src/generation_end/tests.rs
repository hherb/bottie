//! Tests for how a chat run's end is read, stored and reported.

use std::sync::{Arc, Mutex};

use super::*;
use crate::{
    diagnostics::Diagnostics,
    storage::{MessageState, NewProviderRun, NewStoredMessage, StoredReasoningEffort, StoredRole},
};

/// The error a tool round returns when it sees the stop signal before its task is dropped.
fn tool_loop_cancelled() -> ProviderError {
    ProviderError::internal("The native tool loop was cancelled.", None)
}

#[test]
fn an_error_after_stop_is_a_stop_not_a_failure() {
    assert_eq!(
        run_end(Ok(Err(tool_loop_cancelled())), true),
        RunEnd::Cancelled
    );
    assert_eq!(run_end(Err(Aborted), true), RunEnd::Cancelled);
}

#[test]
fn an_error_without_stop_stays_a_failure() {
    assert_eq!(
        run_end(Ok(Err(tool_loop_cancelled())), false),
        RunEnd::Failed(tool_loop_cancelled())
    );
}

#[test]
fn an_answer_that_was_whole_before_stop_stays_complete() {
    assert_eq!(run_end(Ok(Ok(None)), true), RunEnd::Completed(None));
}

#[test]
fn a_stopped_run_is_stored_and_reported_as_cancelled() {
    let path = std::env::temp_dir()
        .join("bottie-generation-tests")
        .join(format!("{}.sqlite3", uuid::Uuid::new_v4()));
    let store = ConversationStore::initialize(path).unwrap();
    let conversation = store.create_conversation("Stop").unwrap();
    let request = store
        .append_message_with_attachments(
            NewStoredMessage {
                conversation_id: conversation.id.clone(),
                role: StoredRole::User,
                text: "Hello".into(),
                reasoning: None,
                state: MessageState::Final,
                provider_id: None,
                model_id: None,
            },
            &[],
        )
        .unwrap();
    store
        .start_provider_run(NewProviderRun {
            id: "run-one".into(),
            conversation_id: conversation.id.clone(),
            request_message_id: request.id,
            provider_id: "ollama".into(),
            model_id: "model".into(),
            reasoning_effort: StoredReasoningEffort::Off,
            temperature: None,
            max_output_tokens: None,
        })
        .unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    let sent = events.clone();
    let channel = Channel::new(move |body| {
        sent.lock()
            .unwrap()
            .push(body.deserialize::<serde_json::Value>().unwrap());
        Ok(())
    });

    tauri::async_runtime::block_on(record_run_end(
        run_end(Ok(Err(tool_loop_cancelled())), true),
        "ollama",
        "run-one",
        &store,
        &Diagnostics::default(),
        &channel,
    ));

    let messages = store.load_conversation(&conversation.id).unwrap().messages;
    assert_eq!(
        messages[1].provider_run.as_ref().unwrap().state,
        ProviderRunState::Cancelled
    );
    let events = events.lock().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["type"], "cancelled");
}
