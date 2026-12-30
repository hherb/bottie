//! Servers that number their tool calls per response reuse an id such as `call_0` in every round (#350).

use super::*;

/// Runs one durable round of clock calls whose provider ids are given.
fn clock_round(
    store: &ConversationStore,
    run_id: &str,
    state: &mut ToolLoopState,
    call_ids: &[&str],
) -> Result<Vec<String>, ProviderError> {
    execute_openai_tool_round(
        store,
        run_id,
        &mut GenerationToolEmbedder,
        state,
        call_ids
            .iter()
            .map(|id| OpenAiToolCall::fixture(id, "current_time", json!({})))
            .collect(),
        &ToolLoopCancellation::default(),
        false,
        None,
        None,
        None,
    )
    .map(|results| results.into_iter().map(|r| r.tool_call_id).collect())
}

/// Returns how many calls and how many results the store holds for the run's reply.
fn stored_calls_and_results(store: &ConversationStore, conversation_id: &str) -> (usize, usize) {
    let conversation = store.load_conversation(conversation_id).unwrap();
    let calls = &conversation.messages[1]
        .provider_run
        .as_ref()
        .unwrap()
        .tool_invocations;
    let results = calls.iter().filter(|call| call.result.is_some()).count();
    (calls.len(), results)
}

#[test]
fn an_id_reused_in_a_later_round_is_stored_twice_and_returned_unchanged() {
    // The longest id an adapter accepts must still fit once the store's form names the round.
    let longest = "x".repeat(512);
    for id in ["call_0", longest.as_str()] {
        let (store, conversation_id, _, run_id) = active_run("openai");
        let mut state = ToolLoopState::new(Instant::now());
        for _ in 0..2 {
            assert_eq!(
                clock_round(&store, &run_id, &mut state, &[id]).unwrap(),
                [id]
            );
        }
        assert_eq!(stored_calls_and_results(&store, &conversation_id), (2, 2));
    }
}

#[test]
fn an_id_repeated_inside_one_round_is_refused_before_any_call_runs() {
    let (store, conversation_id, _, run_id) = active_run("openai");
    let mut state = ToolLoopState::new(Instant::now());
    let error = clock_round(&store, &run_id, &mut state, &["call_0", "call_0"]).unwrap_err();
    assert_eq!(error.code, ProviderErrorCode::MalformedResponse);
    assert!(error.message.contains("same id"), "{}", error.message);
    assert_eq!(stored_calls_and_results(&store, &conversation_id), (0, 0));
}

#[test]
#[ignore = "requires loopback fixture access"]
fn a_generation_finishes_when_the_server_reuses_its_call_ids() {
    let (store, conversation_id, _, run_id) = active_run("omlx");
    let tool_round = || {
        sse_response(&[json!({"choices": [{"delta": {"tool_calls": [{
            "index": 0, "id": "call_0", "type": "function",
            "function": {"name": "current_time", "arguments": "{}"}
        }]}}]})])
    };
    let answer = sse_response(&[json!({"choices": [{"delta": {"content": "Two looks."}}]})]);
    let (base_url, requests, server) = response_fixture_server(
        "text/event-stream",
        vec![tool_round(), tool_round(), answer],
    );
    let indexer = SemanticIndexer::start(
        std::env::temp_dir().join(format!("bottie-reused-id-{}", uuid::Uuid::new_v4())),
        store.clone(),
        Diagnostics::default(),
    );
    let request: ChatRequest = serde_json::from_value(json!({
        "providerId": "omlx", "modelId": "tool-model",
        "messages": [{"role": "user", "content": [{"type": "text", "text": "Check the clock."}]}],
    }))
    .unwrap();
    tauri::async_runtime::block_on(stream_omlx_tools(
        OmlxProvider::with_base_url(&base_url).unwrap(),
        request,
        RecordingSink::default(),
        store.clone(),
        run_id,
        indexer.query_embedder(),
        ToolLoopCancellation::default(),
        None,
        None,
        None,
        Arc::new(crate::python_approval::PythonApprovalController::default()),
        None,
    ))
    .expect("a reused call id must not end the generation");
    server.join().unwrap();
    let requests = requests.lock().unwrap();
    let messages = requests[2]["messages"].as_array().unwrap();
    assert_eq!(messages[2]["tool_call_id"], "call_0");
    assert_eq!(messages[4]["tool_call_id"], "call_0");
    assert_eq!(stored_calls_and_results(&store, &conversation_id), (2, 2));
}
