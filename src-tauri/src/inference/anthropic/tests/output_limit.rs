//! A reply cut at the output-token limit is reported to the sink (#351).

use super::*;
use crate::inference::test_sinks::LimitSink;

/// Streams one text reply with the given stop reason and returns how often it was reported.
fn reports(stop_reason: &str) -> usize {
    let sink = LimitSink::default();
    let mut round = AnthropicResponseAccumulator::default();
    let end = format!(
        r#"{{"type":"message_delta","delta":{{"stop_reason":"{stop_reason}"}},"usage":{{"output_tokens":9}}}}"#
    );
    for event in [
        r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":"Half a sen"}}"#,
        r#"{"type":"content_block_stop","index":0}"#,
        &end,
        r#"{"type":"message_stop"}"#,
    ] {
        let event = decode_stream_payload(event).unwrap();
        process_stream_event(event, &sink, &mut round, false).unwrap();
    }
    round.finish().unwrap();
    sink.take_reports()
}

#[test]
fn only_a_reply_cut_at_a_token_limit_is_reported() {
    // The model's context window can fill before the requested limit is reached.
    for cut in ["max_tokens", "model_context_window_exceeded"] {
        assert_eq!(reports(cut), 1, "{cut}");
    }
    for whole in ["end_turn", "stop_sequence", "refusal"] {
        assert_eq!(reports(whole), 0, "{whole}");
    }
}

#[test]
fn a_tool_call_cut_at_the_limit_fails_with_the_limit_as_the_cause() {
    let delta = r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"query\":\"rel"}}"#;
    let stop = r#"{"type":"content_block_stop","index":0}"#;
    // The stop reason comes after the block, so the cut is known only then. A gateway may leave the block open.
    for (blocks, other) in [
        (&[delta, stop][..], "not complete JSON"),
        (&[stop], "did not end with the tool_use stop reason"),
        (&[delta], "incomplete content blocks"),
    ] {
        let end = |reason: &str| {
            let mut round = AnthropicResponseAccumulator::default();
            let reason = format!(
                r#"{{"type":"message_delta","delta":{{"stop_reason":"{reason}"}},"usage":{{"output_tokens":9}}}}"#
            );
            let start = r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_1","name":"search_memory","input":{}}}"#;
            let events = [&[start], blocks, &[&reason, r#"{"type":"message_stop"}"#]].concat();
            apply_all(&mut round, events.into_iter().map(String::from))
                .and_then(|()| round.finish())
                .err()
                .expect("the call is not whole")
        };
        for cut in ["max_tokens", "model_context_window_exceeded"] {
            let error = end(cut);
            assert!(error.message.contains("output limit"), "{}", error.message);
            assert!(!error.retryable);
        }
        let error = end("end_turn");
        assert!(error.message.contains("invalid native tool call"));
        assert!(error.diagnostic.unwrap().contains(other));
    }
}
