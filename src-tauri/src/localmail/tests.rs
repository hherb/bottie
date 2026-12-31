//! Focused Localmail configuration and native-boundary tests.

use std::{collections::HashMap, fs, sync::Mutex};

use super::*;

#[derive(Default)]
struct TestCredentialStore {
    values: Mutex<HashMap<String, String>>,
    /// Makes every change of the vault fail, as when the user cancels the unlock prompt.
    refuse_changes: std::sync::atomic::AtomicBool,
    /// Makes only storing a key fail.
    refuse_set: std::sync::atomic::AtomicBool,
}

impl TestCredentialStore {
    /// Fails while the fixture refuses changes.
    fn check_change(&self) -> Result<(), ProviderError> {
        if self
            .refuse_changes
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return Err(ProviderError::internal("unlock cancelled", None));
        }
        Ok(())
    }
}

impl CredentialStore for TestCredentialStore {
    fn configured(&self, provider_id: &str) -> Result<bool, ProviderError> {
        Ok(self
            .values
            .lock()
            .expect("credential lock")
            .contains_key(provider_id))
    }

    fn unlocked(&self, provider_id: &str) -> Result<bool, ProviderError> {
        self.configured(provider_id)
    }

    fn biometric_protected(&self) -> bool {
        true
    }

    fn get(&self, provider_id: &str) -> Result<Option<String>, ProviderError> {
        Ok(self
            .values
            .lock()
            .expect("credential lock")
            .get(provider_id)
            .cloned())
    }

    fn set(&self, provider_id: &str, api_key: &str) -> Result<(), ProviderError> {
        self.check_change()?;
        if self.refuse_set.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(ProviderError::internal("vault write failed", None));
        }
        self.values
            .lock()
            .expect("credential lock")
            .insert(provider_id.into(), api_key.into());
        Ok(())
    }

    fn delete(&self, provider_id: &str) -> Result<(), ProviderError> {
        self.check_change()?;
        self.values
            .lock()
            .expect("credential lock")
            .remove(provider_id);
        Ok(())
    }
}

#[test]
fn localmail_origins_are_https_roots_without_embedded_request_data() {
    assert_eq!(
        normalize_origin(" https://mail.example:8443 ").expect("valid origin"),
        "https://mail.example:8443/"
    );
    for invalid in [
        "http://mail.example/",
        "https://user:secret@mail.example/",
        "https://mail.example/v1",
        "https://mail.example/?token=secret",
        "https://mail.example/#setup",
        "file:///tmp/localmail",
    ] {
        assert!(normalize_origin(invalid).is_err(), "{invalid}");
    }
}

#[test]
fn fingerprints_and_api_keys_are_closed_and_bounded() {
    assert_eq!(
        normalize_certificate_sha256(&"A".repeat(CERTIFICATE_SHA256_HEX_LENGTH))
            .expect("valid fingerprint"),
        "a".repeat(CERTIFICATE_SHA256_HEX_LENGTH)
    );
    assert!(normalize_certificate_sha256("abcd").is_err());
    assert_eq!(
        normalize_api_key(" lmk_test-value ").expect("API key"),
        "lmk_test-value"
    );
    assert!(normalize_api_key("").is_err());
    assert!(normalize_api_key("ordinary-expiring-login-token").is_err());
    assert!(normalize_api_key("lmk_").is_err());
    assert!(normalize_api_key("lmk_key with spaces").is_err());
    assert!(normalize_api_key("line\nbreak").is_err());
    assert!(normalize_api_key(&"x".repeat(MAX_API_KEY_LENGTH + 1)).is_err());
}

#[test]
fn api_key_drafts_reject_the_old_login_token_contract_and_unknown_fields() {
    let draft = serde_json::json!({
        "origin": "https://mail.example", "certificateSha256": "a".repeat(64),
        "apiKey": "lmk_fixture-key"
    });
    assert!(serde_json::from_value::<LocalmailConnectionDraft>(draft.clone()).is_ok());
    let mut old = draft.clone();
    old["bearerToken"] = serde_json::json!("old-login-token");
    assert!(serde_json::from_value::<LocalmailConnectionDraft>(old).is_err());
    let mut update = draft;
    update["removeApiKey"] = serde_json::json!(false);
    assert!(serde_json::from_value::<LocalmailConnectionUpdate>(update.clone()).is_ok());
    update["removeToken"] = serde_json::json!(true);
    assert!(serde_json::from_value::<LocalmailConnectionUpdate>(update).is_err());
}

#[test]
fn persisted_connection_contains_no_api_key() {
    let directory = std::env::temp_dir().join(format!("bottie-localmail-{}", uuid::Uuid::new_v4()));
    let path = directory.join("localmail.json");
    let credentials = TestCredentialStore::default();
    let status = update_connection(
        &path,
        &credentials,
        LocalmailConnectionUpdate {
            origin: "https://mail.example:8443".into(),
            certificate_sha256: "b".repeat(CERTIFICATE_SHA256_HEX_LENGTH),
            api_key: Some("lmk_vault-only-key".into()),
            remove_api_key: false,
        },
    )
    .expect("connection should save");

    assert!(status.credential_configured);
    assert!(status.credential_unlocked);
    assert!(status.biometric_protected);
    let persisted = fs::read_to_string(&path).expect("persisted connector settings");
    assert!(persisted.contains("https://mail.example:8443/"));
    assert!(persisted.contains(&"b".repeat(CERTIFICATE_SHA256_HEX_LENGTH)));
    assert!(!persisted.contains("lmk_vault-only-key"));
    assert_eq!(
        credentials
            .get(LOCALMAIL_CREDENTIAL_ID)
            .expect("credential read")
            .as_deref(),
        Some("lmk_vault-only-key")
    );
    fs::remove_dir_all(directory).expect("remove test directory");
}

#[test]
fn connection_status_survives_reopen_and_api_key_removal() {
    let directory = std::env::temp_dir().join(format!("bottie-localmail-{}", uuid::Uuid::new_v4()));
    let path = directory.join("localmail.json");
    let credentials = TestCredentialStore::default();
    update_connection(
        &path,
        &credentials,
        LocalmailConnectionUpdate {
            origin: "https://mail.example".into(),
            certificate_sha256: "c".repeat(CERTIFICATE_SHA256_HEX_LENGTH),
            api_key: Some("lmk_first-key".into()),
            remove_api_key: false,
        },
    )
    .expect("initial connection");
    let status = connection_status(&path, &credentials).expect("reopened status");
    assert_eq!(status.origin.as_deref(), Some("https://mail.example/"));
    assert!(status.credential_configured);

    let removed = update_connection(
        &path,
        &credentials,
        LocalmailConnectionUpdate {
            origin: status.origin.expect("origin"),
            certificate_sha256: status.certificate_sha256.expect("pin"),
            api_key: None,
            remove_api_key: true,
        },
    )
    .expect("API key removal");
    assert!(!removed.credential_configured);
    assert!(load_config(&path).expect("config reload").is_some());
    fs::remove_dir_all(directory).expect("remove test directory");
}

/// Saves one connection with the given origin, certificate digit and key.
fn save(
    path: &Path,
    credentials: &TestCredentialStore,
    origin: &str,
    certificate: &str,
    api_key: Option<&str>,
) -> Result<LocalmailConnectionStatus, ProviderError> {
    let update = LocalmailConnectionUpdate {
        origin: origin.into(),
        certificate_sha256: certificate.repeat(CERTIFICATE_SHA256_HEX_LENGTH),
        api_key: api_key.map(Into::into),
        remove_api_key: false,
    };
    update_connection(path, credentials, update)
}

#[test]
fn a_saved_key_never_follows_the_connection_to_another_origin() {
    let directory = std::env::temp_dir().join(format!("bottie-localmail-{}", uuid::Uuid::new_v4()));
    let path = directory.join("localmail.json");
    let credentials = TestCredentialStore::default();
    let key = || credentials.get(LOCALMAIL_CREDENTIAL_ID).unwrap();
    let origin = || load_config(&path).unwrap().unwrap().origin;
    save(
        &path,
        &credentials,
        "https://old.example",
        "a",
        Some("lmk_old"),
    )
    .unwrap();

    // The same server, spelled another way or with a renewed certificate, keeps its key.
    save(&path, &credentials, " https://OLD.example:443/ ", "b", None).unwrap();
    assert_eq!(key().as_deref(), Some("lmk_old"));

    // When the vault refuses, the connection stays with the server that the key is for.
    credentials
        .refuse_changes
        .store(true, std::sync::atomic::Ordering::Relaxed);
    for new_key in [None, Some("lmk_new")] {
        save(&path, &credentials, "https://new.example", "a", new_key).unwrap_err();
        assert_eq!(origin(), "https://old.example/");
        assert_eq!(key().as_deref(), Some("lmk_old"));
    }
    credentials
        .refuse_changes
        .store(false, std::sync::atomic::Ordering::Relaxed);

    let status = save(&path, &credentials, "https://new.example", "a", None).unwrap();
    assert!(!status.credential_configured);
    assert_eq!(key(), None);

    save(
        &path,
        &credentials,
        "https://third.example",
        "a",
        Some("lmk_third"),
    )
    .unwrap();
    assert_eq!(origin(), "https://third.example/");
    assert_eq!(key().as_deref(), Some("lmk_third"));

    // When only the new key cannot be stored, the new server has none, not the old one's.
    credentials
        .refuse_set
        .store(true, std::sync::atomic::Ordering::Relaxed);
    save(
        &path,
        &credentials,
        "https://fourth.example",
        "a",
        Some("lmk_fourth"),
    )
    .unwrap_err();
    assert_eq!(origin(), "https://fourth.example/");
    assert_eq!(key(), None);
    credentials
        .refuse_set
        .store(false, std::sync::atomic::Ordering::Relaxed);
    save(
        &path,
        &credentials,
        "https://third.example",
        "a",
        Some("lmk_third"),
    )
    .unwrap();

    // An unreadable connection file does not say which server the key was for.
    fs::write(&path, "damaged").unwrap();
    let status = save(&path, &credentials, "https://third.example", "a", None).unwrap();
    assert!(!status.credential_configured);
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn replacement_and_removal_cannot_be_requested_together() {
    let directory = std::env::temp_dir().join(format!("bottie-localmail-{}", uuid::Uuid::new_v4()));
    let path = directory.join("localmail.json");
    let credentials = TestCredentialStore::default();
    let error = update_connection(
        &path,
        &credentials,
        LocalmailConnectionUpdate {
            origin: "https://mail.example".into(),
            certificate_sha256: "d".repeat(CERTIFICATE_SHA256_HEX_LENGTH),
            api_key: Some("lmk_new-key".into()),
            remove_api_key: true,
        },
    )
    .expect_err("conflicting credential update must fail");

    assert_eq!(
        error.message,
        "Choose either a replacement Localmail API key or API key removal."
    );
    assert!(!path.exists());
}

#[test]
#[ignore = "requires a live Localmail HTTPS server on its default loopback port"]
fn live_localmail_identity_probe_is_bounded_and_path_free() {
    let result = tauri::async_runtime::block_on(inspect_server("https://127.0.0.1:8443"))
        .expect("live Localmail identity probe");

    assert_eq!(result.origin, "https://127.0.0.1:8443/");
    assert_eq!(result.api_major, LOCALMAIL_API_MAJOR);
    assert!(!result.server_version.is_empty());
    assert_eq!(
        result.certificate_sha256.len(),
        CERTIFICATE_SHA256_HEX_LENGTH
    );
}
