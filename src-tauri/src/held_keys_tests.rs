//! Tests of the keys held back after a damaged settings file.

use std::collections::BTreeMap;

use super::*;
use crate::{
    credentials::provider_credential_status, inference::save_provider_settings,
    provider_registry::routed_provider,
};

/// A vault in memory, shared by the key stores of two app starts.
struct Vault(Mutex<BTreeMap<String, String>>);

impl Vault {
    /// Starts with the key of a gateway for each given provider.
    fn with_keys(ids: &[&str]) -> Arc<Self> {
        let keys = ids.iter().map(|id| (id.to_string(), "gateway-key".into()));
        Arc::new(Self(Mutex::new(keys.collect())))
    }
}

impl CredentialStore for Vault {
    fn configured(&self, provider_id: &str) -> Result<bool, ProviderError> {
        Ok(self.0.lock().unwrap().contains_key(provider_id))
    }

    fn unlocked(&self, provider_id: &str) -> Result<bool, ProviderError> {
        self.configured(provider_id)
    }

    fn biometric_protected(&self) -> bool {
        false
    }

    fn get(&self, provider_id: &str) -> Result<Option<String>, ProviderError> {
        Ok(self.0.lock().unwrap().get(provider_id).cloned())
    }

    fn set(&self, provider_id: &str, api_key: &str) -> Result<(), ProviderError> {
        if api_key == "refused" {
            return Err(ProviderError::internal("unlock cancelled", None));
        }
        let mut keys = self.0.lock().unwrap();
        keys.insert(provider_id.into(), api_key.into());
        Ok(())
    }

    fn delete(&self, provider_id: &str) -> Result<(), ProviderError> {
        let mut keys = self.0.lock().unwrap();
        if keys.get(provider_id).is_some_and(|key| key == "locked") {
            return Err(ProviderError::internal("unlock cancelled", None));
        }
        keys.remove(provider_id);
        Ok(())
    }
}

/// The config folder of one test, with the settings file and the list of held keys.
struct Config(PathBuf);

impl Config {
    fn new() -> Self {
        let folder = std::env::temp_dir().join(format!("bottie-held-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&folder).unwrap();
        Self(folder)
    }

    /// Returns a folder whose settings file was cut off in the middle of a write.
    fn damaged() -> Self {
        let config = Self::new();
        fs::write(config.settings(), br#"{"omlxBaseUrl":"http://127"#).unwrap();
        config
    }

    fn settings(&self) -> PathBuf {
        self.0.join("providers.json")
    }

    /// Where a settings file that cannot be used is kept.
    fn unusable(&self) -> PathBuf {
        self.0.join("providers.json.unusable")
    }

    fn held(&self) -> PathBuf {
        self.0.join("held-api-keys.json")
    }

    /// Does what the app start does with the two files.
    fn start(&self, vault: &Arc<Vault>) -> (HeldKeyStore, ProviderSet, Option<String>) {
        let keys = HeldKeyStore::open(vault.clone(), self.held());
        let start = providers_at_start(&self.settings(), &keys);
        (keys, start.providers, start.problem)
    }

    /// Returns whether the first-run screen of the next start says that the settings were reset.
    fn reset(&self) -> bool {
        let keys = HeldKeyStore::open(Vault::with_keys(&[]), self.held());
        providers_at_start(&self.settings(), &keys).reset
    }

    /// Writes good settings, as the page does soon after a start.
    fn save(&self, setup_completed: bool) {
        let settings = ProviderSettings {
            setup_completed,
            ..ProviderSettings::default()
        };
        save_provider_settings(&self.settings(), &settings).unwrap();
    }
}

impl Drop for Config {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Every provider whose endpoint can be changed, plus a search key, whose server is fixed.
const ALL: [&str; 4] = ["openai", "anthropic", "qwen-image", "brave"];

#[test]
fn a_damaged_settings_file_keeps_a_gateway_key_from_the_default_endpoint() {
    let config = Config::damaged();
    let (keys, providers, problem) = config.start(&Vault::with_keys(&ALL));

    assert_eq!(providers.settings(), ProviderSettings::default());
    for id in ["openai", "anthropic"] {
        let error = routed_provider(id, &providers, &keys)
            .err()
            .expect("a held key must not reach a provider");
        assert!(
            error.message.contains("Enter the key again"),
            "{}",
            error.message
        );
    }
    assert!(keys.get("qwen-image").is_err());
    assert_eq!(keys.get("brave").unwrap().as_deref(), Some("gateway-key"));
    assert!(routed_provider("ollama", &providers, &keys).is_ok());

    let problem = problem.expect("the diagnostics should say what happened");
    assert!(problem.contains("line 1"), "{problem}");
    assert!(problem.contains("built-in settings"), "{problem}");
    assert!(problem.contains("providers.json.unusable"), "{problem}");
    // The endpoints that the user has to enter again may still be readable in it.
    let kept = fs::read(config.unusable()).unwrap();
    assert_eq!(kept, br#"{"omlxBaseUrl":"http://127"#);
}

#[test]
fn settings_that_cannot_be_read_hold_the_keys_and_are_kept() {
    let config = Config::new();
    // A folder in the place of the file makes the read fail.
    fs::create_dir_all(config.settings()).unwrap();
    let (keys, providers, problem) = config.start(&Vault::with_keys(&ALL));

    assert!(keys.get("openai").is_err());
    assert!(problem.is_some());
    save_provider_settings(&config.settings(), &providers.settings()).unwrap();
    assert!(config.unusable().is_dir());
}

#[test]
fn settings_that_parse_but_are_not_valid_hold_the_keys_too() {
    let config = Config::new();
    let mut settings = serde_json::to_value(ProviderSettings::default()).unwrap();
    settings["openaiBaseUrl"] = "http://gateway.example/v1/".into();
    fs::write(config.settings(), settings.to_string()).unwrap();

    let (keys, _, problem) = config.start(&Vault::with_keys(&ALL));

    assert!(keys.get("openai").is_err());
    assert!(problem.is_some());
}

#[test]
fn held_keys_stay_held_after_the_damaged_file_was_replaced() {
    let config = Config::damaged();
    let vault = Vault::with_keys(&ALL);
    let (_, providers, _) = config.start(&vault);
    // The page remembers the selected model soon after the start, which writes a good file.
    save_provider_settings(&config.settings(), &providers.settings()).unwrap();

    let (keys, _, problem) = config.start(&vault);

    assert!(problem.is_none());
    assert!(keys.get("openai").is_err());
    assert!(keys.get("anthropic").is_err());
}

#[test]
fn entering_or_removing_a_key_ends_the_hold_for_that_key_only() {
    let config = Config::damaged();
    let vault = Vault::with_keys(&ALL);
    let (keys, providers, _) = config.start(&vault);
    save_provider_settings(&config.settings(), &providers.settings()).unwrap();

    assert!(keys.set("openai", "refused").is_err());
    assert!(keys.get("openai").is_err(), "the old key is still saved");
    keys.set("openai", "new-key").unwrap();
    vault.set("anthropic", "locked").unwrap();
    assert!(keys.delete("anthropic").is_err());
    assert!(keys.get("anthropic").is_err(), "the key is still saved");
    vault.set("anthropic", "gateway-key").unwrap();
    keys.delete("anthropic").unwrap();
    vault.set("anthropic", "entered-later").unwrap();

    // The same holds now and after the next start.
    for keys in [keys, config.start(&vault).0] {
        assert_eq!(keys.get("openai").unwrap().as_deref(), Some("new-key"));
        assert_eq!(
            keys.get("anthropic").unwrap().as_deref(),
            Some("entered-later")
        );
        assert!(keys.get("qwen-image").is_err());
    }

    // Damage at a later start holds every key again.
    fs::write(config.settings(), b"{").unwrap();
    assert!(config.start(&vault).0.get("openai").is_err());
}

#[test]
fn a_provider_without_a_saved_key_just_has_none() {
    let config = Config::damaged();
    let (keys, ..) = config.start(&Vault::with_keys(&["openai", "brave"]));

    assert_eq!(keys.get("anthropic").unwrap(), None);
    let held = |id| provider_credential_status(&keys, id).unwrap().held;
    assert!(held("openai"));
    assert!(!held("anthropic"));
    assert!(!held("brave"));
}

#[test]
fn a_good_settings_file_holds_nothing() {
    let config = Config::new();
    config.save(false);
    let (keys, _, problem) = config.start(&Vault::with_keys(&ALL));
    assert!(problem.is_none());
    assert!(ALL.iter().all(|id| keys.get(id).unwrap().is_some()));
    assert!(!config.held().exists());
}

#[test]
fn a_missing_settings_file_holds_the_keys_that_are_still_in_the_vault() {
    // The config folder was deleted to reset the app, so the endpoint of a gateway key is lost (#365).
    let config = Config::new();
    let vault = Vault::with_keys(&ALL);
    for _ in ["missing", "saved since"] {
        let (keys, ..) = config.start(&vault);
        for id in ["openai", "anthropic", "qwen-image"] {
            let error = keys.get(id).unwrap_err();
            assert!(error.message.contains("missing"), "{}", error.message);
        }
        assert!(keys.get("brave").unwrap().is_some());
        config.save(false);
    }
}

#[test]
fn a_true_first_start_is_silent_and_takes_new_keys() {
    let config = Config::new();
    fs::remove_dir(&config.0).unwrap(); // the config folder does not exist yet
    let vault = Vault::with_keys(&[]);
    let (keys, _, problem) = config.start(&vault);
    assert!(problem.is_none());
    assert_eq!(keys.get("openai").unwrap(), None);
    assert!(!provider_credential_status(&keys, "openai").unwrap().held);

    config.save(true);
    keys.set("openai", "first-key").unwrap();
    for keys in [keys, config.start(&vault).0] {
        assert_eq!(keys.get("openai").unwrap().as_deref(), Some("first-key"));
    }
}

#[test]
fn a_reset_is_reported_until_the_setup_is_finished_again() {
    let config = Config::damaged();
    assert!(config.reset());
    // Bottie was closed before the setup was finished. The file it wrote meanwhile is good.
    config.save(false);
    assert!(config.reset());
    config.save(true);
    assert!(!config.reset());

    assert!(!Config::new().reset(), "a first start is no reset");

    // The unusable file could not be put aside, because the hold could not be stored.
    let config = Config::damaged();
    fs::create_dir_all(config.held()).unwrap();
    assert!(config.reset());
    assert!(!config.unusable().exists());
}

#[test]
fn a_list_of_held_keys_that_cannot_be_read_holds_them_all() {
    let cut_off = Config::new();
    fs::write(cut_off.held(), b"[\"ope").unwrap();
    let unreadable = Config::new();
    fs::create_dir_all(unreadable.held()).unwrap();

    for config in [cut_off, unreadable] {
        let (keys, _, problem) = config.start(&Vault::with_keys(&ALL));
        assert!(keys.get("openai").is_err());
        assert!(keys.get("anthropic").is_err());
        assert!(keys.get("qwen-image").is_err());
        assert!(keys.get("brave").is_ok());
        let problem = problem.expect("the diagnostics should say why");
        assert!(problem.contains("list of held API keys"), "{problem}");
    }
}

#[test]
fn a_hold_for_a_missing_file_that_cannot_be_stored_is_reported() {
    let config = Config::new();
    let keys = HeldKeyStore::open(Vault::with_keys(&ALL), config.held());
    // Only now, so that the list could be read and not be written.
    fs::create_dir_all(config.held()).unwrap();
    let problem = providers_at_start(&config.settings(), &keys).problem;

    assert!(keys.get("openai").is_err());
    assert!(problem.unwrap().contains("could not be stored"));
}

#[test]
fn a_hold_that_cannot_be_stored_still_works_and_says_so() {
    let config = Config::damaged();
    // A folder in the place of the list makes its write fail.
    fs::create_dir_all(config.held()).unwrap();
    let (keys, _, problem) = config.start(&Vault::with_keys(&ALL));

    assert!(keys.get("openai").is_err());
    assert!(problem.unwrap().contains("could not be stored"));
    // Without a stored hold, only the damaged file makes the next start hold the keys again.
    assert!(config.settings().exists());
    // A removed key needs no hold, so the removal did not fail.
    keys.delete("anthropic").unwrap();
    // The new key is in the vault, but the next start would not know that it may be used.
    let error = keys.set("openai", "new-key").unwrap_err();
    assert!(
        error.message.contains("Enter it again"),
        "{}",
        error.message
    );
    assert!(keys.get("openai").is_err());
}
