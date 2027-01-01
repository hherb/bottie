//! Limits on what one streamed Ollama response may hold.

use super::*;

#[test]
fn rejects_a_round_whose_thinking_and_text_together_pass_the_text_limit() {
    use crate::inference::limits::MAX_ROUND_TEXT_BYTES;

    let mut round = OllamaToolRound {
        thinking: String::new(),
        content: String::new(),
        tool_calls: Vec::new(),
        usage: None,
    };
    let sink = RecordingSink::default();
    let half = MAX_ROUND_TEXT_BYTES / 2;
    let line = |thinking: String, content: String| {
        serde_json::json!({"message": {"role": "assistant", "thinking": thinking, "content": content}})
            .to_string()
    };
    process_stream_line(
        &line("x".repeat(half), String::new()),
        &sink,
        &mut round,
        false,
    )
    .unwrap();

    // Stored text counts too, not only stored reasoning and the incoming delta.
    process_stream_line(
        &line(String::new(), "x".repeat(half / 2)),
        &sink,
        &mut round,
        false,
    )
    .unwrap();

    let error = process_stream_line(
        &line(
            String::new(),
            "x".repeat(MAX_ROUND_TEXT_BYTES - half - half / 2 + 1),
        ),
        &sink,
        &mut round,
        false,
    )
    .expect_err("one byte past the round limit must fail");
    assert_eq!(error.code.as_str(), "malformed_response");
}

#[test]
fn long_provider_error_messages_are_truncated_in_http_and_stream_errors() {
    let long = "k".repeat(5_000);
    let http = normalize_response_error(
        StatusCode::BAD_REQUEST,
        &serde_json::json!({"error": long}).to_string(),
    );
    let stream = decode_stream_line(&serde_json::json!({"error": long}).to_string())
        .expect_err("a stream error event must fail");
    for error in [http, stream] {
        assert_eq!(
            error.message.chars().count(),
            crate::inference::limits::MAX_PROVIDER_MESSAGE_CHARACTERS + 1
        );
        assert!(error.message.ends_with('…'));
    }
}

#[test]
fn rejects_more_tool_calls_and_longer_arguments_than_the_other_adapters_accept() {
    use crate::inference::limits::{MAX_STREAMED_ARGUMENT_BYTES, MAX_STREAMED_TOOL_CALLS};

    let call = |query: String| {
        let function = serde_json::json!({"name": "search_memory", "arguments": {"query": query}});
        serde_json::json!({"message": {"tool_calls": [{"function": function}]}}).to_string()
    };
    let mut round = OllamaToolRound {
        thinking: String::new(),
        content: String::new(),
        tool_calls: Vec::new(),
        usage: None,
    };
    let sink = RecordingSink::default();
    // A stream that never sends `done` could otherwise add calls without end.
    for _ in 0..MAX_STREAMED_TOOL_CALLS {
        process_stream_line(&call("release".into()), &sink, &mut round, false).unwrap();
    }
    let error = process_stream_line(&call("release".into()), &sink, &mut round, false).unwrap_err();
    assert_eq!(error.code, ProviderErrorCode::MalformedResponse);

    let error = decode_stream_line(&call("x".repeat(MAX_STREAMED_ARGUMENT_BYTES))).unwrap_err();
    assert_eq!(error.code, ProviderErrorCode::MalformedResponse);
}
