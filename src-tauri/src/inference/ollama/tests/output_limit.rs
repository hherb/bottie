//! A reply cut at the output-token limit is reported to the sink (#351).

use super::*;
use crate::inference::test_sinks::LimitSink;

/// Streams one complete response line and returns how often it reported the output limit.
fn reports(line: serde_json::Value) -> usize {
    let sink = LimitSink::default();
    let mut round = OllamaToolRound {
        thinking: String::new(),
        content: String::new(),
        tool_calls: Vec::new(),
        usage: None,
    };
    process_stream_line(&line.to_string(), &sink, &mut round, false).unwrap();
    sink.take_reports()
}

#[test]
fn only_a_reply_that_ends_at_the_length_limit_is_reported() {
    let text = serde_json::json!({"content": "Half a sen"});
    let end = |reason: serde_json::Value| {
        reports(serde_json::json!({"message": text, "done": true, "done_reason": reason}))
    };
    assert_eq!(end("length".into()), 1);
    for other in ["stop".into(), serde_json::Value::Null, 7.into()] {
        assert_eq!(end(other.clone()), 0, "{other}");
    }
}

#[test]
fn a_round_that_goes_on_with_a_complete_tool_call_is_not_reported() {
    let call = serde_json::json!({"function": {"name": "current_time", "arguments": {}}});
    let message = serde_json::json!({"tool_calls": [call]});
    let line = serde_json::json!({"message": message, "done": true, "done_reason": "length"});
    assert_eq!(reports(line), 0);
}
