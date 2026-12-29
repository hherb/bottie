//! Limits on what one streamed Anthropic response may hold.

use super::*;

#[test]
fn counts_what_a_block_starts_with_and_the_blocks_themselves() {
    use crate::inference::limits::{
        MAX_ROUND_TEXT_BYTES, MAX_STREAMED_ARGUMENT_BYTES, MAX_STREAMED_TOOL_CALLS,
    };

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
    // A block that has stopped counts like an open one.
    let stop = |index| format!(r#"{{"type":"content_block_stop","index":{index}}}"#);
    apply_all(&mut response, (0..512).map(stop)).unwrap();
    let error = apply_all(&mut response, [empty(1_024)]).unwrap_err();
    assert_eq!(error.code.as_str(), "malformed_response");

    let mut response = AnthropicResponseAccumulator::default();
    let call = |index| {
        let id = format!("toolu_{index}");
        start(
            index,
            serde_json::json!({"type": "tool_use", "id": id, "name": "t", "input": {}}),
        )
    };
    apply_all(&mut response, (0..MAX_STREAMED_TOOL_CALLS).map(call)).unwrap();
    let error = apply_all(&mut response, [call(MAX_STREAMED_TOOL_CALLS)]).unwrap_err();
    assert_eq!(error.code.as_str(), "malformed_response");

    let mut response = AnthropicResponseAccumulator::default();
    let input = serde_json::json!({"query": "x".repeat(MAX_STREAMED_ARGUMENT_BYTES)});
    let call = serde_json::json!({"type": "tool_use", "id": "toolu_1", "name": "search_memory", "input": input});
    let error = apply_all(&mut response, [start(0, call)]).unwrap_err();
    assert_eq!(error.code.as_str(), "malformed_response");
}
