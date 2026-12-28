//! Decoding of streamed Chat Completions events and reassembly of their tool-call fragments.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

use super::super::super::{
    limits::MAX_STREAMED_ARGUMENT_BYTES,
    types::{ProviderError, Usage},
};
use super::{
    FUNCTION_TOOL_TYPE, MAX_PROVIDER_CALL_ID_CHARACTERS, MAX_STREAMED_TOOL_CALLS,
    MAX_TOOL_NAME_CHARACTERS, OpenAiToolCall,
};

#[derive(Default, Deserialize)]
struct StreamChunk {
    #[serde(default)]
    choices: Vec<Choice>,
    usage: Option<WireUsage>,
}

#[derive(Deserialize)]
struct Choice {
    delta: Delta,
}

#[derive(Default, Deserialize)]
struct Delta {
    content: Option<String>,
    reasoning_content: Option<String>,
    #[serde(default)]
    tool_calls: Vec<OpenAiToolCallDelta>,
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
    let delta = chunk
        .choices
        .into_iter()
        .next()
        .map(|choice| choice.delta)
        .unwrap_or_default();
    Ok(DecodedStreamEvent {
        text_delta: delta.content.unwrap_or_default(),
        reasoning_delta: delta.reasoning_content.unwrap_or_default(),
        tool_call_deltas: delta.tool_calls,
        usage: chunk.usage.map(|usage| Usage {
            input_tokens: usage.prompt_tokens,
            output_tokens: usage.completion_tokens,
            cost_usd: usage.cost_usd,
        }),
        done: false,
    })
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
                if call.kind.as_deref() != Some(FUNCTION_TOOL_TYPE) {
                    return Err(malformed_tool_call("tool-call type was not function"));
                }
                let tool_name = bounded_identity(
                    Some(call.tool_name),
                    MAX_TOOL_NAME_CHARACTERS,
                    "missing or overlong tool name",
                )?;
                let arguments: Value = serde_json::from_str(&call.arguments)
                    .map_err(|_| malformed_tool_call("arguments were not complete JSON"))?;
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
    let Some(next) = next else {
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
