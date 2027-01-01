use std::{fs, path::Path, time::Duration};

use serde::{Deserialize, Serialize};
use url::{Host, Url};

use crate::{atomic_file::replace_file, web_policy::WebNetworkPolicy};

use super::{GenerationLimits, ProviderError};

mod redaction;

pub(crate) use redaction::redact_diagnostic;

/// Built-in loopback root for oMLX.
pub const DEFAULT_OMLX_BASE_URL: &str = "http://127.0.0.1:8000/";
/// Built-in loopback root for Ollama.
pub const DEFAULT_OLLAMA_BASE_URL: &str = "http://127.0.0.1:11434/";
/// Built-in OpenAI API root.
pub const DEFAULT_OPENAI_BASE_URL: &str = "https://api.openai.com/v1/";
/// Built-in Anthropic API root.
pub const DEFAULT_ANTHROPIC_BASE_URL: &str = "https://api.anthropic.com/v1/";
/// Built-in international DashScope API root for the exact Qwen-Image-2.0 adapter.
pub const DEFAULT_QWEN_IMAGE_BASE_URL: &str = "https://dashscope-intl.aliyuncs.com/api/v1/";
/// Built-in fixed web-search provider retained for existing settings files.
pub const DEFAULT_WEB_SEARCH_PROVIDER_ID: &str = "brave";
/// Maximum time allowed to establish a provider connection.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// Maximum time allowed for model discovery and connection tests.
pub const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(5);
/// Maximum idle period while waiting for the next streaming response chunk.
pub const STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(120);

/// Persisted provider configuration. Secrets are deliberately absent.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ProviderSettings {
    /// Normalized oMLX loopback root.
    pub omlx_base_url: String,
    /// Normalized Ollama loopback root.
    pub ollama_base_url: String,
    /// Normalized OpenAI-compatible HTTPS API root.
    #[serde(default = "default_openai_base_url")]
    pub openai_base_url: String,
    /// Normalized Anthropic-compatible HTTPS API root.
    #[serde(default = "default_anthropic_base_url")]
    pub anthropic_base_url: String,
    /// Normalized credential-free DashScope or Model Studio workspace API root.
    #[serde(default = "default_qwen_image_base_url")]
    pub qwen_image_base_url: String,
    /// Fixed native search adapter used by explicitly enabled Web calls.
    #[serde(default = "default_web_search_provider_id")]
    pub web_search_provider_id: String,
    /// User-configurable restrictions layered over the fixed public-Web baseline.
    #[serde(default)]
    pub web_network_policy: WebNetworkPolicy,
    #[serde(default)]
    /// Durable output and tool budgets applied to every newly accepted answer.
    pub generation_limits: GenerationLimits,
    /// Whether the native first-run provider and privacy disclosure was completed.
    #[serde(default = "legacy_setup_completed")]
    pub setup_completed: bool,
    #[serde(default)]
    /// Last successfully selected provider.
    pub last_provider_id: Option<String>,
    #[serde(default)]
    /// Last successfully selected provider-owned model.
    pub last_model_id: Option<String>,
    #[serde(default)]
    /// Whether supported routes should restore native Memory tools as enabled.
    pub memory_enabled: bool,
    #[serde(default)]
    /// Whether supported routes should restore native Web tools as enabled.
    pub web_enabled: bool,
    #[serde(default)]
    /// Whether supported configured routes should restore native Email tools as enabled.
    pub email_enabled: bool,
}

impl Default for ProviderSettings {
    fn default() -> Self {
        Self {
            omlx_base_url: DEFAULT_OMLX_BASE_URL.into(),
            ollama_base_url: DEFAULT_OLLAMA_BASE_URL.into(),
            openai_base_url: DEFAULT_OPENAI_BASE_URL.into(),
            anthropic_base_url: DEFAULT_ANTHROPIC_BASE_URL.into(),
            qwen_image_base_url: DEFAULT_QWEN_IMAGE_BASE_URL.into(),
            web_search_provider_id: DEFAULT_WEB_SEARCH_PROVIDER_ID.into(),
            web_network_policy: WebNetworkPolicy::default(),
            generation_limits: GenerationLimits::default(),
            setup_completed: false,
            last_provider_id: None,
            last_model_id: None,
            memory_enabled: false,
            web_enabled: false,
            email_enabled: false,
        }
    }
}

impl ProviderSettings {
    /// Validates and normalizes every persisted setting.
    pub fn normalized(self) -> Result<Self, ProviderError> {
        Ok(Self {
            omlx_base_url: validate_local_base_url("oMLX", &self.omlx_base_url)?.to_string(),
            ollama_base_url: validate_local_base_url("Ollama", &self.ollama_base_url)?.to_string(),
            openai_base_url: validate_remote_base_url("OpenAI-compatible", &self.openai_base_url)?
                .to_string(),
            anthropic_base_url: validate_remote_base_url(
                "Anthropic-compatible",
                &self.anthropic_base_url,
            )?
            .to_string(),
            qwen_image_base_url: crate::image_generation::validate_qwen_image_base_url(
                &self.qwen_image_base_url,
            )?
            .to_string(),
            web_search_provider_id: normalize_web_search_provider_id(&self.web_search_provider_id)?,
            web_network_policy: self
                .web_network_policy
                .normalized()
                .map_err(|error| ProviderError::invalid_request(error.message()))?,
            setup_completed: self.setup_completed,
            generation_limits: self.generation_limits.validated()?,
            last_provider_id: normalize_provider_id(self.last_provider_id)?,
            last_model_id: normalize_model_id(self.last_model_id)?,
            memory_enabled: self.memory_enabled,
            web_enabled: self.web_enabled,
            email_enabled: self.email_enabled,
        })
    }
}

/// Accepts only Bottie's fixed native web-search adapters.
fn normalize_web_search_provider_id(value: &str) -> Result<String, ProviderError> {
    match value.trim() {
        "brave" => Ok("brave".into()),
        "exa" => Ok("exa".into()),
        _ => Err(ProviderError::invalid_request(
            "Choose a supported web search engine.",
        )),
    }
}

/// Normalizes an optional remembered provider identity.
fn normalize_provider_id(value: Option<String>) -> Result<Option<String>, ProviderError> {
    match value.as_deref().map(str::trim) {
        None | Some("") => Ok(None),
        Some("omlx") => Ok(Some("omlx".into())),
        Some("ollama") => Ok(Some("ollama".into())),
        Some("openai") => Ok(Some("openai".into())),
        Some("anthropic") => Ok(Some("anthropic".into())),
        Some(_) => Err(ProviderError::invalid_request(
            "The remembered provider is not supported.",
        )),
    }
}

/// Validates a credential-free HTTPS API root for a remote compatible provider.
pub fn validate_remote_base_url(
    provider_name: &str,
    candidate: &str,
) -> Result<Url, ProviderError> {
    let mut url = Url::parse(candidate.trim()).map_err(|_| {
        ProviderError::invalid_request(format!(
            "Enter a complete {provider_name} API root such as https://api.example.com/v1/."
        ))
    })?;
    let has_credentials = !url.username().is_empty() || url.password().is_some();
    if url.scheme() != "https"
        || url.host().is_none()
        || has_credentials
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(ProviderError::invalid_request(format!(
            "{provider_name} must use an HTTPS API root without credentials, query parameters, or fragments."
        )));
    }
    if !url.path().ends_with('/') {
        let path = format!("{}/", url.path());
        url.set_path(&path);
    }
    Ok(url)
}

fn default_openai_base_url() -> String {
    DEFAULT_OPENAI_BASE_URL.into()
}

fn default_anthropic_base_url() -> String {
    DEFAULT_ANTHROPIC_BASE_URL.into()
}

fn default_qwen_image_base_url() -> String {
    DEFAULT_QWEN_IMAGE_BASE_URL.into()
}

fn default_web_search_provider_id() -> String {
    DEFAULT_WEB_SEARCH_PROVIDER_ID.into()
}

/// Treats settings written before the first-run flow existed as already acknowledged.
fn legacy_setup_completed() -> bool {
    true
}

/// Normalizes and bounds an optional remembered model identity.
fn normalize_model_id(value: Option<String>) -> Result<Option<String>, ProviderError> {
    match value.as_deref().map(str::trim) {
        None | Some("") => Ok(None),
        Some(model_id) if model_id.len() <= 512 => Ok(Some(model_id.into())),
        Some(_) => Err(ProviderError::invalid_request(
            "The remembered model identifier is too long.",
        )),
    }
}

/// Validates a root HTTP(S) loopback endpoint and returns its normalized URL.
pub fn validate_local_base_url(provider_name: &str, candidate: &str) -> Result<Url, ProviderError> {
    let mut url = Url::parse(candidate.trim()).map_err(|_| {
        ProviderError::invalid_request(format!(
            "Enter a complete {provider_name} endpoint such as http://127.0.0.1:8000/."
        ))
    })?;
    let is_http = matches!(url.scheme(), "http" | "https");
    let is_loopback = match url.host() {
        Some(Host::Ipv4(address)) => address.is_loopback(),
        Some(Host::Ipv6(address)) => address.is_loopback(),
        Some(Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
        None => false,
    };
    let has_credentials = !url.username().is_empty() || url.password().is_some();
    let has_extra_parts =
        url.query().is_some() || url.fragment().is_some() || !matches!(url.path(), "" | "/");
    if !is_http || !is_loopback || has_credentials || has_extra_parts {
        return Err(ProviderError::invalid_request(format!(
            concat!(
                "{provider_name} must use a root HTTP loopback endpoint without credentials, ",
                "query parameters, or fragments."
            ),
            provider_name = provider_name,
        )));
    }
    url.set_path("/");
    Ok(url)
}

/// Loads and validates provider settings, returning defaults when the file does not exist.
pub fn load_provider_settings(path: &Path) -> Result<ProviderSettings, ProviderError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ProviderSettings::default());
        }
        Err(error) => {
            return Err(ProviderError::internal(
                "Could not read provider settings.",
                Some(error.to_string()),
            ));
        }
    };
    serde_json::from_slice::<ProviderSettings>(&bytes)
        .map_err(|error| {
            // The text of a JSON error can quote the file, and this reaches the exported diagnostics.
            let place = format!("line {} column {}", error.line(), error.column());
            ProviderError::internal(
                "Local provider settings are malformed; defaults will be used.",
                Some(format!("{:?} error at {place}", error.classify())),
            )
        })?
        .normalized()
}

/// Persists non-secret provider settings as formatted JSON, replacing the old file in one step.
pub fn save_provider_settings(
    path: &Path,
    settings: &ProviderSettings,
) -> Result<(), ProviderError> {
    let bytes = serde_json::to_vec_pretty(settings).map_err(|error| {
        ProviderError::internal(
            "Could not encode provider settings.",
            Some(error.to_string()),
        )
    })?;
    replace_file(path, &bytes).map_err(|error| {
        ProviderError::internal("Could not save provider settings.", Some(error.to_string()))
    })
}

/// Marks first-run setup complete only for a validated remembered provider/model pair.
pub fn persist_completed_first_run_setup(
    path: &Path,
    mut settings: ProviderSettings,
) -> Result<ProviderSettings, ProviderError> {
    if settings.last_provider_id.is_none() || settings.last_model_id.is_none() {
        return Err(ProviderError::invalid_request(
            "Choose an available provider and model before finishing setup.",
        ));
    }
    settings.setup_completed = true;
    let settings = settings.normalized()?;
    save_provider_settings(path, &settings)?;
    Ok(settings)
}

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;
