//! Provider-neutral inference orchestration and concrete provider adapters.

mod anthropic;
mod generation_limits;
mod limits;
mod multimodal;
mod ollama;
mod omlx;
mod openai;
mod provider;
mod settings;
mod sse;
#[cfg(test)]
mod test_sinks;
mod types;

pub use anthropic::AnthropicProvider;
pub(crate) use anthropic::{AnthropicToolCall, AnthropicToolResult, AnthropicToolSession};
pub(crate) use generation_limits::GenerationLimits;
pub use ollama::OllamaProvider;
pub(crate) use ollama::{OllamaToolCall, OllamaToolResult, OllamaToolSession};
pub use omlx::OmlxProvider;
pub(crate) use omlx::OmlxToolSession;
pub use openai::OpenAiProvider;
pub(crate) use openai::{OpenAiToolCall, OpenAiToolResult, OpenAiToolSession};
pub use provider::{InferenceProvider, StreamSink};
#[cfg(test)]
pub(crate) use settings::STREAM_IDLE_TIMEOUT;
pub use settings::{
    ProviderSettings, load_provider_settings, persist_completed_first_run_setup,
    save_provider_settings,
};
pub(crate) use settings::{redact_diagnostic, validate_remote_base_url};
#[cfg(test)]
pub(crate) use types::ChatSettings;
pub use types::{
    AudioMediaType, ChatRequest, ChatRole, ChatRun, ChatTurn, ContentBlock, ImageMediaType,
    ModelInfo, ProviderError, ProviderErrorCode, ReasoningEffort, StreamEvent, Usage,
};
