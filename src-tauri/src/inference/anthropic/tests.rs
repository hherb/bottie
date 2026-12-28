//! Anthropic protocol and request-shape tests.

use super::*;
use crate::{
    inference::{ContentBlock, ImageMediaType},
    tool_contract::{
        memory_tool_definitions, web_fetch_tool_definition, web_search_tool_definition,
    },
};

#[test]
fn decodes_current_nullable_structured_model_capabilities_and_context_limits() {
    let models = decode_model_list(
        br#"{
            "data": [
                {
                    "id": "claude-opus-4-6",
                    "type": "model",
                    "display_name": "Claude Opus 4.6",
                    "max_input_tokens": 1000000,
                    "max_tokens": 128000,
                    "capabilities": {
                        "image_input": {"supported": true},
                        "code_execution": {"supported": true},
                        "unknown_future_field": {"supported": true}
                    }
                },
                {
                    "id": "claude-legacy-current",
                    "type": "model",
                    "display_name": "Claude Legacy Current",
                    "max_input_tokens": null,
                    "capabilities": null
                }
            ],
            "first_id": "claude-opus-4-6",
            "has_more": false,
            "last_id": "claude-legacy-current"
        }"#,
    )
    .expect("current Anthropic Models shape should decode");

    assert_eq!(models.len(), 2);
    assert_eq!(models[0].max_context_tokens, Some(1_000_000));
    assert!(models[0].capabilities.vision);
    assert!(!models[0].capabilities.tools);
    assert_eq!(models[1].max_context_tokens, None);
    assert!(!models[1].capabilities.vision);
}

#[test]
fn preserves_omitted_and_legacy_array_capabilities_for_compatible_endpoints() {
    let models = decode_model_list(
        br#"{
            "data": [
                {"id": "omitted", "type": "model"},
                {"id": "compatible", "capabilities": ["vision", "tools"]}
            ]
        }"#,
    )
    .expect("omitted and compatible legacy capabilities should decode");

    assert!(!models[0].capabilities.tools);
    assert!(models[1].capabilities.vision);
    assert!(models[1].capabilities.tools);
}

#[test]
fn rejects_wrong_anthropic_model_identity_shapes() {
    for fixture in [
        br#"{"data":[{"id":7,"type":"model"}]}"#.as_slice(),
        br#"{"data":[{"id":"claude","type":null}]}"#.as_slice(),
        br#"{"data":[{"id":"claude","type":"not-a-model"}]}"#.as_slice(),
        br#"{"data":{}}"#.as_slice(),
    ] {
        let error = decode_model_list(fixture).expect_err("wrong identity shapes should fail");
        assert_eq!(error.code, ProviderErrorCode::MalformedResponse);
        assert!(
            !error
                .message
                .contains(&String::from_utf8_lossy(fixture).to_string())
        );
    }
}

#[test]
fn decodes_text_thinking_usage_and_completion() {
    let models = decode_model_list(
        br#"{"data":[{"id":"claude-example","capabilities":["vision","tools"]}]}"#,
    )
    .unwrap();
    assert!(models[0].capabilities.vision);
    assert!(models[0].capabilities.tools);
    let text = decode_stream_payload(concat!(
        r#"{"type":"content_block_delta","index":0,"delta":{"#,
        r#""type":"text_delta","text":"Hi"}}"#,
    ))
    .unwrap();
    assert_eq!(text.text_delta(), Some("Hi"));
    let reasoning = decode_stream_payload(concat!(
        r#"{"type":"content_block_delta","index":0,"delta":{"#,
        r#""type":"thinking_delta","thinking":"Check"}}"#,
    ))
    .unwrap();
    assert_eq!(reasoning.reasoning_delta(), Some("Check"));
    assert!(matches!(
        decode_stream_payload(r#"{"type":"message_stop"}"#).unwrap(),
        DecodedEvent::Done
    ));
}

#[test]
fn maps_closed_tools_and_fragmented_calls_into_correlated_messages() {
    let mut request = AnthropicChatRequest::with_tools(
        text_request("Recall the release note"),
        memory_tool_definitions().into(),
    );
    let initial = serde_json::to_value(&request).unwrap();
    assert_eq!(initial["tools"].as_array().map(Vec::len), Some(3));
    assert_eq!(initial["tools"][0]["name"], "search_memory");
    assert_eq!(
        initial["tools"][0]["input_schema"]["additionalProperties"],
        false
    );

    let round = fragmented_tool_round();
    assert_eq!(round.tool_calls.len(), 1);
    assert_eq!(round.tool_calls[0].call_id(), "toolu_1");
    assert_eq!(round.tool_calls[0].tool_name(), "search_memory");
    assert_eq!(round.tool_calls[0].arguments()["query"], "release");

    request
        .append_tool_exchange(
            round,
            vec![AnthropicToolResult {
                tool_use_id: "toolu_1".into(),
                content: r#"{"ok":true}"#.into(),
                is_error: false,
            }],
        )
        .unwrap();
    let follow_up = serde_json::to_value(request).unwrap();
    assert_eq!(follow_up["messages"][1]["role"], "assistant");
    assert_eq!(follow_up["messages"][1]["content"][0]["type"], "thinking");
    assert_eq!(
        follow_up["messages"][1]["content"][0]["signature"],
        "opaque-signature"
    );
    assert_eq!(follow_up["messages"][1]["content"][1]["type"], "tool_use");
    assert_eq!(follow_up["messages"][2]["role"], "user");
    assert_eq!(
        follow_up["messages"][2]["content"][0]["type"],
        "tool_result"
    );
    assert_eq!(
        follow_up["messages"][2]["content"][0]["tool_use_id"],
        "toolu_1"
    );
}

#[test]
fn maps_the_clock_when_memory_and_web_are_both_disabled() {
    let body = serde_json::to_value(
        AnthropicToolSession::new(text_request("What time is it?"), false)
            .unwrap()
            .request,
    )
    .unwrap();

    assert_eq!(body["tools"].as_array().map(Vec::len), Some(1));
    assert_eq!(body["tools"][0]["name"], "current_time");
}

#[test]
fn maps_web_tools_after_memory_when_explicitly_enabled() {
    let mut web_only = text_request("Find the current release");
    web_only.web_enabled = true;
    let web_only =
        serde_json::to_value(AnthropicToolSession::new(web_only, false).unwrap().request).unwrap();
    assert_eq!(web_only["tools"].as_array().map(Vec::len), Some(3));
    assert_eq!(web_only["tools"][0]["name"], "web_search");
    assert_eq!(web_only["tools"][1]["name"], "web_fetch");
    assert_eq!(web_only["tools"][2]["name"], "current_time");
    assert_eq!(
        web_only["tools"][0]["input_schema"],
        web_search_tool_definition().input_schema
    );
    assert_eq!(
        web_only["tools"][1]["input_schema"],
        web_fetch_tool_definition().input_schema
    );

    let mut combined = text_request("Recall context and check the web");
    combined.memory_enabled = true;
    combined.web_enabled = true;
    let combined =
        serde_json::to_value(AnthropicToolSession::new(combined, false).unwrap().request).unwrap();
    assert_eq!(combined["tools"].as_array().map(Vec::len), Some(6));
    assert_eq!(combined["tools"][0]["name"], "search_memory");
    assert_eq!(combined["tools"][3]["name"], "web_search");
    assert_eq!(combined["tools"][4]["name"], "web_fetch");
    assert_eq!(combined["tools"][5]["name"], "current_time");
}

#[test]
fn maps_email_tools_before_the_clock_when_explicitly_enabled() {
    let mut request = text_request("Find the quarterly plan email");
    request.email_enabled = true;
    let body =
        serde_json::to_value(AnthropicToolSession::new(request, false).unwrap().request).unwrap();

    assert_eq!(body["tools"].as_array().map(Vec::len), Some(4));
    assert_eq!(body["tools"][0]["name"], "search_email");
    assert_eq!(body["tools"][1]["name"], "open_email");
    assert_eq!(body["tools"][2]["name"], "read_email_attachment");
    assert_eq!(body["tools"][3]["name"], "current_time");
}

#[test]
fn maps_python_only_when_a_contained_runtime_is_available() {
    let unavailable = serde_json::to_value(
        AnthropicToolSession::new(text_request("Calculate exactly"), false)
            .unwrap()
            .request,
    )
    .unwrap();
    let available = serde_json::to_value(
        AnthropicToolSession::new(text_request("Calculate exactly"), true)
            .unwrap()
            .request,
    )
    .unwrap();

    assert_eq!(unavailable["tools"].as_array().map(Vec::len), Some(1));
    assert_eq!(available["tools"].as_array().map(Vec::len), Some(2));
    assert_eq!(available["tools"][0]["name"], "current_time");
    assert_eq!(available["tools"][1]["name"], "run_python");
}

#[test]
fn rejects_non_object_arguments_and_mismatched_result_identity() {
    let mut malformed = AnthropicResponseAccumulator::default();
    for payload in [
        r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_1","name":"search_memory","input":{}}}"#,
        r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"[]"}}"#,
    ] {
        malformed
            .apply(decode_stream_payload(payload).unwrap())
            .unwrap();
    }
    let error = malformed
        .apply(decode_stream_payload(r#"{"type":"content_block_stop","index":0}"#).unwrap())
        .expect_err("non-object arguments must fail");
    assert_eq!(error.code.as_str(), "malformed_response");

    let mut request = AnthropicChatRequest::from(text_request("Recall the release note"));
    let error = request
        .append_tool_exchange(
            fragmented_tool_round(),
            vec![AnthropicToolResult {
                tool_use_id: "different_call".into(),
                content: r#"{"ok":true}"#.into(),
                is_error: false,
            }],
        )
        .expect_err("mismatched provider identity must fail");
    assert_eq!(error.code.as_str(), "internal");
}

#[test]
fn rejects_a_round_whose_thinking_and_text_together_pass_the_text_limit() {
    use crate::inference::limits::MAX_ROUND_TEXT_BYTES;

    let mut response = AnthropicResponseAccumulator::default();
    let half = "x".repeat(MAX_ROUND_TEXT_BYTES / 2);
    for payload in [
        r#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}"#.to_owned(),
        r#"{"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}"#.to_owned(),
        format!(r#"{{"type":"content_block_delta","index":0,"delta":{{"type":"thinking_delta","thinking":"{half}"}}}}"#),
        format!(r#"{{"type":"content_block_delta","index":1,"delta":{{"type":"text_delta","text":"{half}"}}}}"#),
    ] {
        response.apply(decode_stream_payload(&payload).unwrap()).unwrap();
    }

    let error = response
        .apply(
            decode_stream_payload(
                r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"!"}}"#,
            )
            .unwrap(),
        )
        .expect_err("one byte past the round limit must fail");
    assert_eq!(error.code.as_str(), "malformed_response");
}

/// Reconstructs one signed-thinking plus fragmented-tool-use response round.
fn fragmented_tool_round() -> AnthropicToolRound {
    let mut response = AnthropicResponseAccumulator::default();
    for payload in [
        r#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}"#,
        r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"checking"}}"#,
        r#"{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"opaque-signature"}}"#,
        r#"{"type":"content_block_stop","index":0}"#,
        r#"{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_1","name":"search_memory","input":{}}}"#,
        r#"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"query\":"}}"#,
        r#"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"\"release\"}"}}"#,
        r#"{"type":"content_block_stop","index":1}"#,
        r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":7}}"#,
        r#"{"type":"message_stop"}"#,
    ] {
        response
            .apply(decode_stream_payload(payload).unwrap())
            .unwrap();
    }
    response.finish().unwrap()
}

/// Builds one text-only Anthropic request for pure request-shape tests.
fn text_request(text: &str) -> ChatRequest {
    serde_json::from_value(serde_json::json!({
        "providerId": "anthropic",
        "modelId": "claude-example",
        "messages": [{"role": "user", "content": [{"type": "text", "text": text}]}]
    }))
    .unwrap()
}

#[test]
fn request_separates_system_turn_and_maps_reasoning() {
    let request: ChatRequest = serde_json::from_str(concat!(
        r#"{"providerId":"anthropic","modelId":"claude-example","messages":["#,
        r#"{"role":"system","content":[{"type":"text","text":"Be brief"}]},"#,
        r#"{"role":"user","content":[{"type":"text","text":"Hi"}]}],"#,
        r#""settings":{"reasoningEffort":"low"}}"#,
    ))
    .unwrap();
    let body = serde_json::to_value(AnthropicChatRequest::from(request)).unwrap();
    assert_eq!(body["system"], "Be brief");
    assert_eq!(body["thinking"]["type"], "adaptive");
    assert_eq!(body["output_config"]["effort"], "low");
    assert!(body.get("temperature").is_none());
}

#[test]
fn request_omits_implicit_sampling_for_models_that_reject_nondefault_temperature() {
    let mut request = text_request("Hi");
    request.model_id = "claude-sonnet-5".into();
    let body = serde_json::to_value(AnthropicChatRequest::from(request)).unwrap();

    assert!(body.get("temperature").is_none());
    assert_eq!(body["thinking"]["type"], "disabled");
}

#[test]
fn request_uses_eight_k_output_tokens_when_no_explicit_limit_is_supplied() {
    let mut request = text_request("Hi");
    request.settings.max_output_tokens = None;
    let body = serde_json::to_value(AnthropicChatRequest::from(request)).unwrap();
    assert_eq!(body["max_tokens"], 8192);
}

#[test]
fn request_serializes_normalized_images_as_anthropic_source_blocks() {
    let mut request: ChatRequest = serde_json::from_str(concat!(
        r#"{"providerId":"anthropic","modelId":"claude-example","messages":["#,
        r#"{"role":"user","content":[{"type":"text","text":"describe this"}]}]}"#,
    ))
    .unwrap();
    request.messages[0].content.push(ContentBlock::Image {
        media_type: ImageMediaType::Jpeg,
        bytes: b"normalized-jpeg".to_vec(),
    });

    let body = serde_json::to_value(AnthropicChatRequest::from(request)).unwrap();

    assert_eq!(body["messages"][0]["content"][0]["type"], "text");
    assert_eq!(body["messages"][0]["content"][1]["type"], "image");
    assert_eq!(
        body["messages"][0]["content"][1]["source"]["media_type"],
        "image/jpeg"
    );
    assert_eq!(
        body["messages"][0]["content"][1]["source"]["data"],
        "bm9ybWFsaXplZC1qcGVn"
    );
}

#[test]
fn long_provider_error_messages_are_truncated_in_http_and_stream_errors() {
    let long = "k".repeat(5_000);
    let http = normalize_response_error(
        StatusCode::UNAUTHORIZED,
        &serde_json::json!({"type": "error", "error": {"type": "authentication_error", "message": long}})
            .to_string(),
    );
    let stream = decode_stream_payload(
        &serde_json::json!({"type": "error", "error": {"type": "overloaded_error", "message": long}})
            .to_string(),
    )
    .err()
    .expect("a stream error event must fail");
    for error in [http, stream] {
        assert_eq!(
            error.message.chars().count(),
            crate::inference::limits::MAX_PROVIDER_MESSAGE_CHARACTERS + 1
        );
        assert!(error.message.ends_with('…'));
    }
}

/// Applies stream payloads in order and returns the first failure.
fn apply_all(
    response: &mut AnthropicResponseAccumulator,
    payloads: impl IntoIterator<Item = String>,
) -> Result<(), ProviderError> {
    payloads
        .into_iter()
        .try_for_each(|payload| response.apply(decode_stream_payload(&payload)?))
}

#[test]
fn counts_what_a_block_starts_with_and_the_blocks_themselves() {
    use crate::inference::limits::{MAX_ROUND_TEXT_BYTES, MAX_STREAMED_ARGUMENT_BYTES};

    // Only deltas used to count, so a stream of block starts could grow without end.
    let start = |index: usize, block: serde_json::Value| {
        serde_json::json!({"type": "content_block_start", "index": index, "content_block": block})
            .to_string()
    };
    let half = "x".repeat(MAX_ROUND_TEXT_BYTES / 2);
    for last in [
        serde_json::json!({"type": "text", "text": "!"}),
        serde_json::json!({"type": "thinking", "thinking": "", "signature": "!"}),
        serde_json::json!({"type": "redacted_thinking", "data": "!"}),
    ] {
        let mut response = AnthropicResponseAccumulator::default();
        let within = [
            start(0, serde_json::json!({"type": "text", "text": half})),
            start(
                1,
                serde_json::json!({"type": "redacted_thinking", "data": half}),
            ),
        ];
        apply_all(&mut response, within).unwrap();
        let error = apply_all(&mut response, [start(2, last)]).unwrap_err();
        assert_eq!(error.code.as_str(), "malformed_response");
    }

    let mut response = AnthropicResponseAccumulator::default();
    let empty = |index| start(index, serde_json::json!({"type": "text", "text": ""}));
    apply_all(&mut response, (0..1_024).map(empty)).unwrap();
    let error = apply_all(&mut response, [empty(1_024)]).unwrap_err();
    assert_eq!(error.code.as_str(), "malformed_response");

    let mut response = AnthropicResponseAccumulator::default();
    let input = serde_json::json!({"query": "x".repeat(MAX_STREAMED_ARGUMENT_BYTES)});
    let call = serde_json::json!({"type": "tool_use", "id": "toolu_1", "name": "search_memory", "input": input});
    let error = apply_all(&mut response, [start(0, call)]).unwrap_err();
    assert_eq!(error.code.as_str(), "malformed_response");
}

#[test]
fn a_text_block_without_text_is_not_sent_back_with_the_tool_results() {
    // The Messages API refuses a request whose assistant turn holds an empty text block.
    let mut response = AnthropicResponseAccumulator::default();
    let payloads = [
        r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#,
        r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":" \n"}}"#,
        r#"{"type":"content_block_stop","index":0}"#,
        r#"{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_1","name":"search_memory","input":{"query":"release"}}}"#,
        r#"{"type":"content_block_stop","index":1}"#,
        r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":7}}"#,
        r#"{"type":"message_stop"}"#,
    ];
    apply_all(&mut response, payloads.map(str::to_owned)).unwrap();
    let round = response.finish().unwrap();

    assert_eq!(round.tool_calls.len(), 1);
    let mut request = AnthropicChatRequest::from(text_request("Recall the release note"));
    let result = AnthropicToolResult {
        tool_use_id: "toolu_1".into(),
        content: r#"{"ok":true}"#.into(),
        is_error: false,
    };
    request.append_tool_exchange(round, vec![result]).unwrap();
    let body = serde_json::to_value(request).unwrap();
    let assistant = body["messages"][1]["content"].as_array().unwrap();
    assert_eq!(assistant.len(), 1);
    assert_eq!(assistant[0]["type"], "tool_use");
}
