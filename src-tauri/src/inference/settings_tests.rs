//! Tests of the provider settings: validation, the settings file and the IPC contract.

use super::*;

#[test]
fn accepts_and_normalizes_root_loopback_endpoints() {
    assert_eq!(
        validate_local_base_url("oMLX", "http://localhost:8123")
            .unwrap()
            .as_str(),
        "http://localhost:8123/"
    );
    assert!(validate_local_base_url("oMLX", "http://[::1]:8000/").is_ok());
}

#[test]
fn rejects_non_loopback_and_credential_shaped_endpoints() {
    for endpoint in [
        "https://example.com/",
        "file:///tmp/models",
        "http://user:secret@127.0.0.1:8000/",
        "http://127.0.0.1:8000/v1",
        "http://127.0.0.1:8000/?token=secret",
        "http://127.0.0.1:8000/#models",
    ] {
        assert!(
            validate_local_base_url("oMLX", endpoint).is_err(),
            "{endpoint}"
        );
    }
}

#[test]
fn accepts_https_compatible_roots_and_rejects_unsafe_remote_urls() {
    assert_eq!(
        validate_remote_base_url("OpenAI-compatible", "https://gateway.example/v1")
            .unwrap()
            .as_str(),
        "https://gateway.example/v1/"
    );
    for endpoint in [
        "http://api.example.com/v1/",
        "https://user:secret@api.example.com/v1/",
        "https://api.example.com/v1/?token=secret",
        "file:///tmp/provider",
    ] {
        assert!(
            validate_remote_base_url("remote", endpoint).is_err(),
            "{endpoint}"
        );
    }
}

#[test]
fn validates_the_qwen_image_workspace_root_without_credentials() {
    let settings = ProviderSettings {
        qwen_image_base_url: "https://workspace.ap-southeast-1.maas.aliyuncs.com/api/v1".into(),
        ..ProviderSettings::default()
    }
    .normalized()
    .expect("a workspace HTTPS root should be accepted");

    assert_eq!(
        settings.qwen_image_base_url,
        "https://workspace.ap-southeast-1.maas.aliyuncs.com/api/v1/"
    );
}

#[test]
fn redacts_secret_shaped_diagnostics() {
    let diagnostic = "request token=alpha&next=1 Authorization: Bearer beta api_key=gamma";
    let redacted = redact_diagnostic(diagnostic);
    assert!(!redacted.contains("alpha"));
    assert!(!redacted.contains("beta"));
    assert!(!redacted.contains("gamma"));
    assert!(redacted.matches("[redacted]").count() >= 3);
}

#[test]
fn settings_round_trip_without_secrets() {
    let directory = std::env::temp_dir().join(format!("bottie-settings-{}", uuid::Uuid::new_v4()));
    let path = directory.join("providers.json");
    let settings = ProviderSettings::default();
    save_provider_settings(&path, &settings).unwrap();
    assert_eq!(load_provider_settings(&path).unwrap(), settings);
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn a_damaged_file_is_reported_by_place_without_quoting_it() {
    let path = std::env::temp_dir().join(format!("bottie-damaged-{}.json", uuid::Uuid::new_v4()));
    fs::write(&path, r#"{"omlxBaseUrl": 1, "apiKey": "test-only-key"}"#).unwrap();
    let error = load_provider_settings(&path).unwrap_err();
    assert_eq!(
        error.diagnostic.as_deref(),
        Some("Data error at line 1 column 17")
    );
    fs::remove_file(path).unwrap();
}

#[test]
fn new_defaults_require_first_run_setup() {
    assert!(!ProviderSettings::default().setup_completed);
    assert!(!ProviderSettings::default().memory_enabled);
    assert!(!ProviderSettings::default().web_enabled);
    assert!(!ProviderSettings::default().email_enabled);
}

#[test]
fn completing_first_run_setup_requires_and_persists_a_provider_pair() {
    let directory = std::env::temp_dir().join(format!("bottie-first-run-{}", uuid::Uuid::new_v4()));
    let path = directory.join("providers.json");
    let missing_selection = ProviderSettings::default();
    assert!(persist_completed_first_run_setup(&path, missing_selection).is_err());
    assert!(!path.exists());

    let configured = ProviderSettings {
        last_provider_id: Some("ollama".into()),
        last_model_id: Some("qwen3:latest".into()),
        ..ProviderSettings::default()
    };
    let completed = persist_completed_first_run_setup(&path, configured).unwrap();
    assert!(completed.setup_completed);
    assert!(load_provider_settings(&path).unwrap().setup_completed);
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn older_settings_files_load_without_a_remembered_selection() {
    let settings: ProviderSettings = serde_json::from_str(
        r#"{"omlxBaseUrl":"http://127.0.0.1:8000/","ollamaBaseUrl":"http://127.0.0.1:11434/"}"#,
    )
    .unwrap();
    assert_eq!(settings.last_provider_id, None);
    assert_eq!(settings.last_model_id, None);
    assert_eq!(settings.openai_base_url, DEFAULT_OPENAI_BASE_URL);
    assert_eq!(settings.anthropic_base_url, DEFAULT_ANTHROPIC_BASE_URL);
    assert_eq!(settings.qwen_image_base_url, DEFAULT_QWEN_IMAGE_BASE_URL);
    assert_eq!(settings.web_search_provider_id, "brave");
    assert_eq!(settings.web_network_policy, WebNetworkPolicy::default());
    assert!(settings.setup_completed);
    assert!(!settings.memory_enabled);
    assert!(!settings.web_enabled);
    assert!(!settings.email_enabled);
}

#[test]
fn validates_and_round_trips_the_secret_free_web_network_policy() {
    let settings = ProviderSettings {
        web_network_policy: WebNetworkPolicy {
            https_only: false,
            allowed_domains: vec![" Rust-Lang.ORG. ".into()],
            blocked_domains: vec!["ads.rust-lang.org".into()],
        },
        ..ProviderSettings::default()
    }
    .normalized()
    .unwrap();

    assert_eq!(
        settings.web_network_policy.allowed_domains,
        ["rust-lang.org"]
    );
    assert_eq!(
        settings.web_network_policy.blocked_domains,
        ["ads.rust-lang.org"]
    );
    assert!(!settings.web_network_policy.https_only);

    let serialized = serde_json::to_value(settings).unwrap();
    assert_eq!(serialized["webNetworkPolicy"]["httpsOnly"], false);
    assert!(serialized.get("credential").is_none());
}

#[test]
fn accepts_only_fixed_web_search_provider_identities() {
    let exa = ProviderSettings {
        web_search_provider_id: "exa".into(),
        ..ProviderSettings::default()
    };
    assert_eq!(exa.normalized().unwrap().web_search_provider_id, "exa");

    let unsupported = ProviderSettings {
        web_search_provider_id: "custom".into(),
        ..ProviderSettings::default()
    };
    assert!(unsupported.normalized().is_err());
}

#[test]
fn validates_a_remembered_provider_and_model_pair() {
    let settings = ProviderSettings {
        last_provider_id: Some("ollama".into()),
        last_model_id: Some("qwen3:latest".into()),
        ..ProviderSettings::default()
    }
    .normalized()
    .unwrap();
    assert_eq!(settings.last_provider_id.as_deref(), Some("ollama"));
    assert_eq!(settings.last_model_id.as_deref(), Some("qwen3:latest"));

    let invalid = ProviderSettings {
        last_provider_id: Some("remote".into()),
        ..ProviderSettings::default()
    };
    assert!(invalid.normalized().is_err());
}

#[test]
fn settings_reject_unknown_webview_fields_including_secret_and_path_shapes() {
    let mut value = serde_json::to_value(ProviderSettings::default()).unwrap();
    value["apiKey"] = serde_json::json!("test-only-key");
    value["databasePath"] = serde_json::json!("/Users/alice/bottie.sqlite3");

    assert!(serde_json::from_value::<ProviderSettings>(value).is_err());

    let mut nested = serde_json::to_value(ProviderSettings::default()).unwrap();
    nested["webNetworkPolicy"]["shellCommand"] = serde_json::json!("open /tmp");
    assert!(serde_json::from_value::<ProviderSettings>(nested).is_err());
}

#[test]
fn settings_serialize_as_an_exact_credential_free_ipc_contract() {
    let value = serde_json::to_value(ProviderSettings::default()).unwrap();
    let keys = value
        .as_object()
        .expect("settings should be an object")
        .keys()
        .cloned()
        .collect::<Vec<_>>();

    assert_eq!(
        keys,
        [
            "anthropicBaseUrl",
            "emailEnabled",
            "generationLimits",
            "lastModelId",
            "lastProviderId",
            "memoryEnabled",
            "ollamaBaseUrl",
            "omlxBaseUrl",
            "openaiBaseUrl",
            "qwenImageBaseUrl",
            "setupCompleted",
            "webEnabled",
            "webNetworkPolicy",
            "webSearchProviderId"
        ]
    );
    assert!(value.get("apiKey").is_none());
    assert_eq!(
        value["generationLimits"],
        serde_json::json!({
            "maxToolRounds": 12, "maxToolCalls": 24, "maxOutputTokens": 8192,
        })
    );
    assert!(value.get("credential").is_none());
    assert!(value.get("filesystemPath").is_none());
}
