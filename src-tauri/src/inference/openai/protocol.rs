//! Pure OpenAI Chat Completions request, stream, and native-tool normalization.

mod stream;

use serde::Serialize;
use serde_json::Value;

use crate::tool_contract::ToolDefinition;

use super::super::{
    multimodal::{OpenAiContent, openai_content},
    types::{ChatRequest, ChatRole, ProviderError, ReasoningEffort},
};
pub(crate) use stream::{DecodedStreamEvent, OpenAiToolCallAccumulator, decode_stream_payload};

const FUNCTION_TOOL_TYPE: &str = "function";
const MAX_PROVIDER_CALL_ID_CHARACTERS: usize = 512;
const MAX_TOOL_NAME_CHARACTERS: usize = 128;
const MAX_STREAMED_TOOL_CALLS: usize = 64;

/// Native OpenAI streaming-chat request body.
#[derive(Serialize)]
pub(super) struct OpenAiChatRequest {
    model: String,
    messages: Vec<OpenAiTurn>,
    stream: bool,
    stream_options: OpenAiStreamOptions,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_completion_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<&'static str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<OpenAiToolDefinition>,
}

#[derive(Serialize)]
struct OpenAiStreamOptions {
    include_usage: bool,
}

#[derive(Serialize)]
struct OpenAiTurn {
    role: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    content: Option<OpenAiContent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_content: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tool_calls: Vec<OpenAiAssistantToolCall>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_call_id: Option<String>,
}

impl From<ChatRequest> for OpenAiChatRequest {
    /// Converts provider-neutral history and settings into Chat Completions fields.
    fn from(request: ChatRequest) -> Self {
        Self {
            model: request.model_id,
            messages: request
                .messages
                .into_iter()
                .map(|turn| OpenAiTurn {
                    role: match turn.role {
                        ChatRole::System => "system",
                        ChatRole::User => "user",
                        ChatRole::Assistant => "assistant",
                    },
                    content: Some(openai_content(turn.content)),
                    reasoning_content: None,
                    tool_calls: Vec::new(),
                    tool_call_id: None,
                })
                .collect(),
            stream: true,
            stream_options: OpenAiStreamOptions {
                include_usage: true,
            },
            max_completion_tokens: request.settings.max_output_tokens,
            reasoning_effort: (request.settings.reasoning_effort == ReasoningEffort::Low)
                .then_some("low"),
            tools: Vec::new(),
        }
    }
}

impl OpenAiChatRequest {
    /// Adds exactly the closed native tool definitions enabled for this request.
    pub(super) fn with_tools(request: ChatRequest, definitions: Vec<ToolDefinition>) -> Self {
        let mut request = Self::from(request);
        request.tools = definitions
            .into_iter()
            .map(OpenAiToolDefinition::from)
            .collect();
        request
    }

    /// Appends one assistant call batch and its exactly correlated tool results.
    pub(super) fn append_tool_exchange(
        &mut self,
        reasoning: String,
        content: String,
        tool_calls: Vec<OpenAiToolCall>,
        results: Vec<OpenAiToolResult>,
    ) -> Result<(), ProviderError> {
        if tool_calls.len() != results.len()
            || tool_calls
                .iter()
                .zip(&results)
                .any(|(call, result)| call.call_id != result.tool_call_id)
        {
            return Err(ProviderError::internal(
                "OpenAI-compatible tool results could not be correlated safely.",
                None,
            ));
        }
        for message in &mut self.messages {
            if let Some(content) = &mut message.content {
                content.remove_audio();
            }
        }
        self.messages.push(OpenAiTurn {
            role: "assistant",
            content: (!content.is_empty()).then_some(OpenAiContent::Text(content)),
            reasoning_content: (!reasoning.is_empty()).then_some(reasoning),
            tool_calls: tool_calls
                .into_iter()
                .map(OpenAiAssistantToolCall::try_from)
                .collect::<Result<Vec<_>, _>>()?,
            tool_call_id: None,
        });
        self.messages
            .extend(results.into_iter().map(|result| OpenAiTurn {
                role: "tool",
                content: Some(OpenAiContent::Text(result.content)),
                reasoning_content: None,
                tool_calls: Vec::new(),
                tool_call_id: Some(result.tool_call_id),
            }));
        Ok(())
    }
}

#[derive(Serialize)]
struct OpenAiToolDefinition {
    #[serde(rename = "type")]
    kind: &'static str,
    function: OpenAiToolDefinitionFunction,
}

#[derive(Serialize)]
struct OpenAiToolDefinitionFunction {
    name: &'static str,
    description: &'static str,
    parameters: Value,
}

impl From<ToolDefinition> for OpenAiToolDefinition {
    /// Preserves Bottie's exact closed definition in Chat Completions function shape.
    fn from(definition: ToolDefinition) -> Self {
        Self {
            kind: FUNCTION_TOOL_TYPE,
            function: OpenAiToolDefinitionFunction {
                name: definition.name,
                description: definition.description,
                parameters: definition.input_schema,
            },
        }
    }
}

#[derive(Serialize)]
pub(crate) struct OpenAiAssistantToolCall {
    id: String,
    #[serde(rename = "type")]
    kind: &'static str,
    function: OpenAiAssistantToolCallFunction,
}

#[derive(Serialize)]
struct OpenAiAssistantToolCallFunction {
    name: String,
    arguments: String,
}

impl TryFrom<OpenAiToolCall> for OpenAiAssistantToolCall {
    type Error = ProviderError;

    /// Serializes validated object arguments back into the required JSON string field.
    fn try_from(call: OpenAiToolCall) -> Result<Self, Self::Error> {
        let arguments = serde_json::to_string(&call.arguments).map_err(|_| {
            ProviderError::internal(
                "OpenAI-compatible tool arguments could not be serialized.",
                None,
            )
        })?;
        Ok(Self {
            id: call.call_id,
            kind: FUNCTION_TOOL_TYPE,
            function: OpenAiAssistantToolCallFunction {
                name: call.tool_name,
                arguments,
            },
        })
    }
}

/// One complete OpenAI provider call ready for strict native validation and dispatch.
#[derive(Clone, Debug)]
pub(crate) struct OpenAiToolCall {
    call_id: String,
    tool_name: String,
    arguments: Value,
}

impl OpenAiToolCall {
    /// Returns the opaque provider identity required on the correlated tool result.
    pub(crate) fn call_id(&self) -> &str {
        &self.call_id
    }

    /// Returns the stable native tool name requested by the provider.
    pub(crate) fn tool_name(&self) -> &str {
        &self.tool_name
    }

    /// Returns raw object arguments for Bottie's strict native contract validation.
    pub(crate) fn arguments(&self) -> &Value {
        &self.arguments
    }

    #[cfg(test)]
    /// Builds one complete provider call without a streamed fixture.
    pub(crate) fn fixture(call_id: &str, tool_name: &str, arguments: Value) -> Self {
        Self {
            call_id: call_id.into(),
            tool_name: tool_name.into(),
            arguments,
        }
    }
}

/// One ordered OpenAI tool result ready for the next Chat Completions request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OpenAiToolResult {
    /// Opaque provider call identity returned without modification.
    pub(crate) tool_call_id: String,
    /// Serialized bounded native success/error envelope supplied as inert message text.
    pub(crate) content: String,
}

#[cfg(test)]
mod tests {
    use super::super::super::limits::MAX_STREAMED_ARGUMENT_BYTES;
    use super::stream::OpenAiToolCallDelta;
    use super::*;

    /// Decodes one complete call delta and returns its accumulator.
    fn call_accumulator(arguments: &str) -> OpenAiToolCallAccumulator {
        let payload = serde_json::json!({
            "choices": [{"delta": {"tool_calls": [{
                "index": 0,
                "id": "call_1",
                "type": "function",
                "function": {"name": "search_memory", "arguments": arguments}
            }]}}]
        });
        let event = decode_stream_payload(&payload.to_string()).unwrap();
        let mut calls = OpenAiToolCallAccumulator::default();
        calls.extend(event.tool_call_deltas).unwrap();
        calls
    }

    /// Decodes one argument-only continuation delta for call index 0.
    fn argument_delta(arguments: &str) -> Vec<OpenAiToolCallDelta> {
        let payload = serde_json::json!({
            "choices": [{"delta": {"tool_calls": [{"index": 0, "function": {"arguments": arguments}}]}}]
        });
        decode_stream_payload(&payload.to_string())
            .unwrap()
            .tool_call_deltas
    }

    #[test]
    fn rejects_streamed_arguments_past_the_shared_limit() {
        let mut calls = call_accumulator("");
        let half = "x".repeat(MAX_STREAMED_ARGUMENT_BYTES / 2);
        calls.extend(argument_delta(&half)).unwrap();
        calls.extend(argument_delta(&half)).unwrap();
        let error = calls
            .extend(argument_delta("x"))
            .expect_err("one byte past the limit must fail");
        assert_eq!(error.code.as_str(), "malformed_response");
    }

    #[test]
    fn rejects_a_streamed_tool_name_past_its_limit() {
        let mut calls = OpenAiToolCallAccumulator::default();
        let payload = serde_json::json!({
            "choices": [{"delta": {"tool_calls": [{
                "index": 0, "function": {"name": "n".repeat(MAX_TOOL_NAME_CHARACTERS + 1)}
            }]}}]
        });
        let event = decode_stream_payload(&payload.to_string()).unwrap();
        let error = calls.extend(event.tool_call_deltas).unwrap_err();
        assert_eq!(error.code.as_str(), "malformed_response");
    }

    #[test]
    fn rejects_non_object_tool_arguments() {
        let error = call_accumulator("[]")
            .finish()
            .expect_err("array arguments must fail");
        assert_eq!(error.code.as_str(), "malformed_response");
    }

    #[test]
    fn rejects_mismatched_tool_result_identity() {
        let request: ChatRequest = serde_json::from_value(serde_json::json!({
            "providerId": "openai",
            "modelId": "gpt-example",
            "messages": [{"role": "user", "content": [{"type": "text", "text": "recall"}]}]
        }))
        .unwrap();
        let mut request = OpenAiChatRequest::from(request);
        let error = request
            .append_tool_exchange(
                String::new(),
                String::new(),
                call_accumulator(r#"{"query":"release"}"#).finish().unwrap(),
                vec![OpenAiToolResult {
                    tool_call_id: "different_call".into(),
                    content: r#"{"ok":true}"#.into(),
                }],
            )
            .expect_err("mismatched identity must fail");
        assert_eq!(error.code.as_str(), "internal");
    }
}
