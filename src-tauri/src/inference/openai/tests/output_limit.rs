//! A reply cut at the output-token limit is reported to the sink (#351).

use super::*;
use crate::inference::test_sinks::LimitSink;

/// Streams one response and returns how often it reported the output limit.
fn reports(events: &[&str]) -> usize {
    stream(events).unwrap()
}

/// Streams one response. Returns how often it reported the output limit, or why it failed.
fn stream(events: &[&str]) -> Result<usize, ProviderError> {
    let sink = LimitSink::default();
    let mut calls = OpenAiToolCallAccumulator::default();
    let mut round = OpenAiToolRound {
        reasoning: String::new(),
        content: String::new(),
        tool_calls: Vec::new(),
        usage: None,
    };
    for event in events.iter().chain(&["[DONE]"]) {
        process_stream_event(
            decode_stream_payload(event)?,
            &sink,
            &mut round,
            &mut calls,
            false,
        )?;
    }
    Ok(sink.take_reports())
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

#[test]
fn a_tool_call_cut_at_the_limit_fails_with_the_limit_as_the_cause() {
    // `""`: cut right after the name. Read as a call without arguments, the tool ran with `{}` (#362).
    for arguments in ["", r#"{\"query\":\"rel"#] {
        let call = format!(
            r#"{{"choices":[{{"delta":{{"tool_calls":[{{"index":0,"id":"call_0","type":"function",
            "function":{{"name":"search_memory","arguments":"{arguments}"}}}}]}},"finish_reason":null}}]}}"#
        );
        let end = |reason: &str| {
            format!(r#"{{"choices":[{{"delta":{{}},"finish_reason":"{reason}"}}]}}"#)
        };
        let error = stream(&[&call, &end("length")]).unwrap_err();
        assert!(error.message.contains("output limit"), "{}", error.message);
        // The same request would reach the same limit.
        assert!(!error.retryable);

        // Without the limit, the same bytes keep their meaning.
        let whole = stream(&[&call, &end("tool_calls")]);
        match arguments {
            "" => assert_eq!(whole.unwrap(), 0),
            _ => assert!(
                whole
                    .unwrap_err()
                    .message
                    .contains("invalid native tool call")
            ),
        }
    }
}
