//! A reply cut at the output-token limit is reported to the sink (#351).

use super::*;
use crate::inference::test_sinks::LimitSink;

/// Streams one response and returns how often it reported the output limit.
fn reports(events: &[&str]) -> usize {
    let sink = LimitSink::default();
    let mut calls = OpenAiToolCallAccumulator::default();
    let mut round = OmlxToolRound {
        reasoning: String::new(),
        content: String::new(),
        tool_calls: Vec::new(),
        usage: None,
    };
    for event in events.iter().chain(&["[DONE]"]) {
        let event = decode_omlx_stream_payload(event).unwrap();
        process_stream_event(event, &sink, &mut round, &mut calls, false).unwrap();
    }
    sink.take_reports()
}

#[test]
fn only_a_reply_that_ends_at_the_length_limit_is_reported() {
    let text = r#"{"choices":[{"delta":{"content":"Half a sen"},"finish_reason":null}]}"#;
    let end =
        |reason: &str| format!(r#"{{"choices":[{{"delta":{{}},"finish_reason":{reason}}}]}}"#);
    assert_eq!(reports(&[text, &end(r#""length""#)]), 1);
    // `7` stands for a server with its own codes: an unknown value must not fail the reply.
    for other in [r#""stop""#, "null", "7"] {
        assert_eq!(reports(&[text, &end(other)]), 0, "{other}");
    }
}

#[test]
fn a_round_that_goes_on_with_a_complete_tool_call_is_not_reported() {
    let call = r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_0","type":"function",
        "function":{"name":"current_time","arguments":"{}"}}]},"finish_reason":"length"}]}"#;
    assert_eq!(reports(&[call]), 0);
}
