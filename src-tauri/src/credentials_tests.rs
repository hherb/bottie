use std::collections::HashSet;

use serde_json::json;

use super::*;

/// In-memory status fixture that panics if status collection tries to read secret values.
struct StatusCredentialStore {
    configured: HashSet<String>,
    unlocked: HashSet<String>,
    fail_status: bool,
}

impl CredentialStore for StatusCredentialStore {
    fn configured(&self, provider_id: &str) -> Result<bool, ProviderError> {
        if self.fail_status {
            return Err(ProviderError::internal(
                "leaky fixture failure",
                Some("token=test-secret path=/Users/alice/vault".into()),
            ));
        }
        Ok(self.configured.contains(provider_id))
    }

    fn unlocked(&self, provider_id: &str) -> Result<bool, ProviderError> {
        Ok(self.unlocked.contains(provider_id))
    }

    fn biometric_protected(&self) -> bool {
        true
    }

    fn get(&self, _provider_id: &str) -> Result<Option<String>, ProviderError> {
        panic!("credential status must not read a secret")
    }

    fn set(&self, _provider_id: &str, _api_key: &str) -> Result<(), ProviderError> {
        panic!("credential status must not write a secret")
    }

    fn delete(&self, _provider_id: &str) -> Result<(), ProviderError> {
        panic!("credential status must not delete a secret")
    }
}

#[test]
fn credential_accounts_are_limited_to_native_providers() {
    assert!(validate_native_credential_provider("openai").is_ok());
    assert!(validate_native_credential_provider("anthropic").is_ok());
    assert!(validate_native_credential_provider("brave").is_ok());
    assert!(validate_native_credential_provider("exa").is_ok());
    assert!(validate_native_credential_provider("qwen-image").is_ok());
    assert!(validate_native_credential_provider("localmail").is_ok());
    assert!(validate_native_credential_provider("ollama").is_err());
    assert!(validate_native_credential_provider("").is_err());
}

#[test]
fn only_existing_locked_credentials_require_authentication() {
    assert!(requires_authentication(true, false));
    assert!(!requires_authentication(false, false));
    assert!(!requires_authentication(true, true));
}

#[test]
fn warms_every_configured_credential_after_one_session_authentication() {
    let mut session = CredentialSession::default();
    let configured = HashSet::from(["openai", "brave", "qwen-image", "localmail"]);
    let mut authentication_count = 0;
    let mut read_ids = Vec::new();

    warm_configured_credentials(
        &mut session,
        &NATIVE_SESSION_CREDENTIAL_IDS,
        |provider_id| Ok(configured.contains(provider_id)),
        || {
            authentication_count += 1;
            Ok(())
        },
        |provider_id| {
            read_ids.push(provider_id.to_owned());
            Ok(Some(format!("secret-{provider_id}")))
        },
    )
    .expect("configured credentials should warm the native session");

    assert_eq!(authentication_count, 1);
    assert_eq!(read_ids, ["openai", "brave", "qwen-image", "localmail"]);
    assert_eq!(session.secrets.len(), 4);
    assert!(session.authenticated);

    warm_configured_credentials(
        &mut session,
        &NATIVE_SESSION_CREDENTIAL_IDS,
        |provider_id| Ok(configured.contains(provider_id)),
        || panic!("an authenticated session must not prompt again"),
        |_| panic!("cached credentials must not be read again"),
    )
    .expect("a warm session should be reusable");
}

#[test]
fn skips_session_authentication_when_no_credentials_are_configured() {
    let mut session = CredentialSession::default();

    warm_configured_credentials(
        &mut session,
        &NATIVE_SESSION_CREDENTIAL_IDS,
        |_| Ok(false),
        || panic!("an empty vault must not prompt"),
        |_| panic!("an empty vault must not be read"),
    )
    .expect("an empty vault should be a no-op");

    assert!(!session.authenticated);
    assert!(session.secrets.is_empty());
}

#[test]
fn reports_saved_and_absent_credentials_as_exact_secret_free_metadata() {
    let credentials = StatusCredentialStore {
        configured: HashSet::from(["openai".into(), "brave".into()]),
        unlocked: HashSet::from(["openai".into()]),
        fail_status: false,
    };

    let statuses = provider_credential_statuses(&credentials)
        .expect("credential status should remain metadata-only");

    assert_eq!(
        serde_json::to_value(statuses).expect("statuses should serialize"),
        json!([
            {
                "providerId": "openai",
                "configured": true,
                "unlocked": true,
                "biometricProtected": true,
                "held": false
            },
            {
                "providerId": "anthropic",
                "configured": false,
                "unlocked": false,
                "biometricProtected": true,
                "held": false
            },
            {
                "providerId": "brave",
                "configured": true,
                "unlocked": false,
                "biometricProtected": true,
                "held": false
            },
            {
                "providerId": "exa",
                "configured": false,
                "unlocked": false,
                "biometricProtected": true,
                "held": false
            },
            {
                "providerId": "qwen-image",
                "configured": false,
                "unlocked": false,
                "biometricProtected": true,
                "held": false
            }
        ])
    );
}

#[test]
fn redacts_credential_status_failures_before_ipc() {
    let credentials = StatusCredentialStore {
        configured: HashSet::new(),
        unlocked: HashSet::new(),
        fail_status: true,
    };

    let error = match provider_credential_statuses(&credentials) {
        Err(error) => error,
        Ok(_) => panic!("vault status failure should remain redacted"),
    };
    let serialized = serde_json::to_string(&error).expect("provider error should serialize");

    assert_eq!(error.code.as_str(), "internal");
    assert_eq!(
        error.message,
        "The operating-system credential vault could not report its status."
    );
    assert_eq!(error.diagnostic, None);
    assert!(!serialized.contains("test-secret"));
    assert!(!serialized.contains("/Users/alice"));
}

#[test]
fn rejects_unknown_status_identities_before_store_access() {
    let credentials = StatusCredentialStore {
        configured: HashSet::new(),
        unlocked: HashSet::new(),
        fail_status: true,
    };

    let error = match provider_credential_status(&credentials, "filesystem") {
        Err(error) => error,
        Ok(_) => panic!("unknown status identity should fail closed"),
    };

    assert_eq!(error.code.as_str(), "invalid_request");
    assert_eq!(error.diagnostic, None);
}

#[test]
fn draft_credential_bypasses_locked_saved_credentials_for_every_route() {
    for id in NATIVE_SESSION_CREDENTIAL_IDS {
        let key = draft_or_saved_credential(Some(" replacement ".into()), true, || {
            panic!("a replacement draft must not access the locked {id} vault")
        })
        .expect("replacement draft");
        assert_eq!(key.as_deref(), Some(" replacement "));
    }
}

#[test]
fn absent_or_blank_draft_uses_the_saved_credential_and_preserves_errors() {
    for draft in [None, Some(" \t ".into())] {
        assert_eq!(
            draft_or_saved_credential(draft.clone(), true, || Ok(Some("saved".into())))
                .expect("saved key")
                .as_deref(),
            Some("saved")
        );
        assert!(
            draft_or_saved_credential(draft, true, || Err(ProviderError::invalid_request(
                "locked"
            )))
            .is_err()
        );
    }
}

#[test]
fn saved_credential_is_never_read_for_a_different_test_target() {
    for draft in [None, Some(" \t ".into())] {
        let key = draft_or_saved_credential(draft, false, || {
            panic!("a changed test endpoint must not read the saved credential")
        })
        .expect("no credential");
        assert_eq!(key, None);
    }
    let key = draft_or_saved_credential(Some("typed".into()), false, || {
        panic!("a typed draft must not read the saved credential")
    })
    .expect("typed draft");
    assert_eq!(key.as_deref(), Some("typed"));
}

#[test]
fn missing_test_key_explains_a_withheld_saved_key_only_for_a_changed_endpoint() {
    let same = missing_test_key("Enter a key.", true);
    let changed = missing_test_key("Enter a key.", false);
    assert_eq!(same.message, "Enter a key.");
    assert!(
        changed
            .message
            .starts_with("Enter a key. A saved key is only sent")
    );
}
