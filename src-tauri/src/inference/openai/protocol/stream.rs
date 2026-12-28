//! Decoding of streamed Chat Completions events and reassembly of their tool-call fragments.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

use super::super::super::{
    limits::{MAX_STREAMED_ARGUMENT_BYTES, MAX_STREAMED_TOOL_CALLS, truncate_provider_message},
    types::{ProviderError, Usage},
};
use super::{
    FUNCTION_TOOL_TYPE, MAX_PROVIDER_CALL_ID_CHARACTERS, MAX_TOOL_NAME_CHARACTERS, OpenAiToolCall,
};

#[derive(Default, Deserialize)]
struct StreamChunk {
    #[serde(default)]
    choices: Vec<Choice>,
    usage: Option<WireUsage>,
    /// Sent in place of a chunk when the server fails in the middle of a reply.
    error: Option<Value>,
}

#[derive(Deserialize)]
struct Choice {
    delta: Delta,
}

#[derive(Default, Deserialize)]
struct Delta {
    content: Option<String>,
    reasoning_content: Option<String>,
    /// An `Option`, because some servers send `null` here in every text chunk.
    tool_calls: Option<Vec<OpenAiToolCallDelta>>,
}

#[derive(Deserialize)]
struct WireUsage {
    prompt_tokens: Option<u64>,
    completion_tokens: Option<u64>,
    #[serde(alias = "cost")]
    cost_usd: Option<f64>,
}

#[derive(Deserialize)]
pub(crate) struct OpenAiToolCallDelta {
    index: usize,
    id: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    function: Option<OpenAiToolCallFunctionDelta>,
}

#[derive(Deserialize)]
struct OpenAiToolCallFunctionDelta {
    name: Option<String>,
    arguments: Option<String>,
}

/// One normalized stream payload whose independent fields can coexist in a provider event.
pub(crate) struct DecodedStreamEvent {
    pub(crate) text_delta: String,
    pub(crate) reasoning_delta: String,
    pub(crate) tool_call_deltas: Vec<OpenAiToolCallDelta>,
    pub(crate) usage: Option<Usage>,
    pub(crate) done: bool,
}

/// Decodes one Chat Completions SSE data payload without performing I/O.
pub(crate) fn decode_stream_payload(payload: &str) -> Result<DecodedStreamEvent, ProviderError> {
    if payload.trim() == "[DONE]" {
        return Ok(DecodedStreamEvent {
            text_delta: String::new(),
            reasoning_delta: String::new(),
            tool_call_deltas: Vec::new(),
            usage: None,
            done: true,
        });
    }
    let chunk: StreamChunk = serde_json::from_str(payload).map_err(|error| {
        ProviderError::malformed(
            "The OpenAI-compatible provider sent a malformed stream event.",
            Some(error.to_string()),
        )
    })?;
    // Not an error: an `error` field that is present and empty.
    let no_error = |error: &Value| {
        error.as_str().is_some_and(str::is_empty)
            || error.as_object().is_some_and(|it| it.is_empty())
    };
    if let Some(error) = chunk.error.filter(|error| !no_error(error)) {
        return Err(stream_error(&error));
    }
    let delta = chunk
        .choices
        .into_iter()
        .next()
        .map(|choice| choice.delta)
        .unwrap_or_default();
    Ok(DecodedStreamEvent {
        text_delta: delta.content.unwrap_or_default(),
        reasoning_delta: delta.reasoning_content.unwrap_or_default(),
        tool_call_deltas: delta.tool_calls.unwrap_or_default(),
        usage: chunk.usage.map(|usage| Usage {
            input_tokens: usage.prompt_tokens,
            output_tokens: usage.completion_tokens,
            cost_usd: usage.cost_usd,
        }),
        done: false,
    })
}

/// Turns the error object of a stream event into the failure of the whole reply.
///
/// The message is the provider's own when it sent one, either as `{"message": …}` or as a
/// bare string, cut to the length Bottie shows.
fn stream_error(error: &Value) -> ProviderError {
    let message = error
        .get("message")
        .unwrap_or(error)
        .as_str()
        .filter(|message| !message.trim().is_empty())
        .map_or_else(
            || {
                "The OpenAI-compatible provider reported an error in the middle of its reply."
                    .to_owned()
            },
            |message| truncate_provider_message(message.to_owned()),
        );
    ProviderError::server(message, Some("OpenAI-compatible stream error".into()))
}

#[derive(Default)]
/// Incrementally reconstructs streamed Chat Completions function-call fragments by index.
pub(crate) struct OpenAiToolCallAccumulator {
    calls: BTreeMap<usize, PartialOpenAiToolCall>,
}

#[derive(Default)]
struct PartialOpenAiToolCall {
    call_id: Option<String>,
    kind: Option<String>,
    tool_name: String,
    arguments: String,
}

impl OpenAiToolCallAccumulator {
    /// Extends partial calls while rejecting conflicting identities and an excessive index set.
    pub(crate) fn extend(&mut self, deltas: Vec<OpenAiToolCallDelta>) -> Result<(), ProviderError> {
        for delta in deltas {
            if !self.calls.contains_key(&delta.index) && self.calls.len() >= MAX_STREAMED_TOOL_CALLS
            {
                return Err(malformed_tool_call("too many streamed call indexes"));
            }
            let call = self.calls.entry(delta.index).or_default();
            merge_identity(
                &mut call.call_id,
                delta.id,
                "conflicting provider call identity",
            )?;
            merge_identity(&mut call.kind, delta.kind, "conflicting tool-call type")?;
            if let Some(function) = delta.function {
                if let Some(name) = function.name {
                    call.tool_name.push_str(&name);
                    if call.tool_name.chars().count() > MAX_TOOL_NAME_CHARACTERS {
                        return Err(malformed_tool_call("streamed tool name exceeded its limit"));
                    }
                }
                if let Some(arguments) = function.arguments {
                    if call.arguments.len().saturating_add(arguments.len())
                        > MAX_STREAMED_ARGUMENT_BYTES
                    {
                        return Err(malformed_tool_call(
                            "streamed tool arguments exceeded their limit",
                        ));
                    }
                    call.arguments.push_str(&arguments);
                }
            }
        }
        Ok(())
    }

    /// Finalizes ordered calls only when identity, function kind, name, and object JSON are valid.
    pub(crate) fn finish(self) -> Result<Vec<OpenAiToolCall>, ProviderError> {
        self.calls
            .into_values()
            .map(|call| {
                let call_id = bounded_identity(
                    call.call_id,
                    MAX_PROVIDER_CALL_ID_CHARACTERS,
                    "missing or overlong provider call identity",
                )?;
                // Some servers leave the type out; a function call is the only kind there is.
                if call.kind.is_some_and(|kind| kind != FUNCTION_TOOL_TYPE) {
                    return Err(malformed_tool_call("tool-call type was not function"));
                }
                let tool_name = bounded_identity(
                    Some(call.tool_name),
                    MAX_TOOL_NAME_CHARACTERS,
                    "missing or overlong tool name",
                )?;
                // Some servers send "" for a tool that takes no arguments.
                let arguments: Value = if call.arguments.trim().is_empty() {
                    Value::Object(Default::default())
                } else {
                    serde_json::from_str(&call.arguments)
                        .map_err(|_| malformed_tool_call("arguments were not complete JSON"))?
                };
                if !arguments.is_object() {
                    return Err(malformed_tool_call("arguments were not a JSON object"));
                }
                Ok(OpenAiToolCall {
                    call_id,
                    tool_name,
                    arguments,
                })
            })
            .collect()
    }
}

fn merge_identity(
    current: &mut Option<String>,
    next: Option<String>,
    diagnostic: &'static str,
) -> Result<(), ProviderError> {
    // Some servers repeat the field as "" in every later fragment of a call.
    let Some(next) = next.filter(|next| !next.is_empty()) else {
        return Ok(());
    };
    if current.as_ref().is_some_and(|current| current != &next) {
        return Err(malformed_tool_call(diagnostic));
    }
    *current = Some(next);
    Ok(())
}

fn bounded_identity(
    value: Option<String>,
    maximum: usize,
    diagnostic: &'static str,
) -> Result<String, ProviderError> {
    value
        .filter(|value| !value.trim().is_empty() && value.chars().count() <= maximum)
        .ok_or_else(|| malformed_tool_call(diagnostic))
}

fn malformed_tool_call(diagnostic: &'static str) -> ProviderError {
    ProviderError::malformed(
        "The OpenAI-compatible provider sent an invalid native tool call.",
        Some(diagnostic.into()),
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::super::super::types::ProviderErrorCode;
    use super::*;

    /// Feeds the `tool_calls` lists of successive stream events into one accumulator.
    fn accumulate(events: &[Value]) -> Result<Vec<OpenAiToolCall>, ProviderError> {
        let mut calls = OpenAiToolCallAccumulator::default();
        for tool_calls in events {
            let payload = json!({"choices": [{"delta": {"tool_calls": tool_calls}}]});
            calls.extend(decode_stream_payload(&payload.to_string())?.tool_call_deltas)?;
        }
        calls.finish()
    }

    #[test]
    fn an_error_object_in_the_stream_fails_the_reply() {
        // vLLM and llama.cpp send this in place of a chunk when the engine fails mid-reply,
        // and then `[DONE]`. Read as an empty chunk, it left a cut-off reply stored as complete.
        for (payload, message) in [
            (
                json!({"error": {"message": "engine crashed"}}),
                "engine crashed",
            ),
            (json!({"error": "engine crashed"}), "engine crashed"),
            (
                json!({"error": {"code": 500}}),
                "The OpenAI-compatible provider reported an error in the middle of its reply.",
            ),
        ] {
            let error = decode_stream_payload(&payload.to_string())
                .err()
                .expect("an error object must fail the stream");
            assert_eq!(error.code, ProviderErrorCode::Server);
            assert_eq!(error.message, message);
        }

        for no_error in [json!(null), json!({}), json!("")] {
            let chunk = json!({"error": no_error, "choices": [{"delta": {"content": "hi"}}]});
            let event = decode_stream_payload(&chunk.to_string()).unwrap();
            assert_eq!(event.text_delta, "hi");
        }
    }

    #[test]
    fn a_null_tool_call_list_is_an_empty_one() {
        let chunk = json!({"choices": [{"delta": {"content": "hi", "tool_calls": null}}]});
        let event = decode_stream_payload(&chunk.to_string()).unwrap();
        assert_eq!(event.text_delta, "hi");
        assert!(event.tool_call_deltas.is_empty());
    }

    #[test]
    fn an_empty_identity_in_a_later_fragment_repeats_nothing() {
        let calls = accumulate(&[
            json!([{"index": 0, "id": "call_1", "type": "function",
                "function": {"name": "search_memory", "arguments": "{\"query\":"}}]),
            json!([{"index": 0, "id": "", "type": "",
                "function": {"name": "", "arguments": "\"release\"}"}}]),
        ])
        .unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].call_id(), "call_1");
        assert_eq!(calls[0].tool_name(), "search_memory");
        assert_eq!(calls[0].arguments(), &json!({"query": "release"}));

        let conflict = accumulate(&[
            json!([{"index": 0, "id": "call_1", "type": "function"}]),
            json!([{"index": 0, "id": "call_2"}]),
        ]);
        assert!(conflict.is_err());
    }

    #[test]
    fn a_call_without_a_type_is_a_function_call() {
        let calls = accumulate(&[json!([{"index": 0, "id": "call_1",
            "function": {"name": "current_time", "arguments": "{}"}}])])
        .unwrap();
        assert_eq!(calls[0].tool_name(), "current_time");

        let other = accumulate(&[json!([{"index": 0, "id": "call_1", "type": "custom",
            "function": {"name": "current_time", "arguments": "{}"}}])]);
        assert!(other.is_err());
    }

    #[test]
    fn empty_arguments_are_an_empty_object() {
        // Some servers send "" for a tool that takes no arguments, such as `current_time`.
        let calls = accumulate(&[json!([{"index": 0, "id": "call_1", "type": "function",
            "function": {"name": "current_time", "arguments": ""}}])])
        .unwrap();
        assert_eq!(calls[0].arguments(), &json!({}));

        let cut_off = accumulate(&[json!([{"index": 0, "id": "call_1", "type": "function",
            "function": {"name": "search_memory", "arguments": "{\"query\":"}}])]);
        assert!(cut_off.is_err());
    }
}
