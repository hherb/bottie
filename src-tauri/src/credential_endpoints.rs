//! Keeps a saved API key with the endpoint it was entered for (#348).

use std::path::Path;

use crate::{
    credentials::CredentialStore,
    image_generation::QWEN_IMAGE_PROVIDER_ID,
    inference::{ProviderError, ProviderSettings, save_provider_settings},
};

/// Saves normalized provider settings and removes the saved key of every endpoint they change.
///
/// No endpoint is stored beside a key, so without this a key would go to whatever server is saved
/// next. The keys go first: if the vault refuses, the old endpoints stay, and if a new key cannot
/// be stored afterwards, the new endpoint has none. Returns the providers whose key was removed.
pub(crate) fn save_settings_without_stale_keys(
    path: &Path,
    credentials: &dyn CredentialStore,
    current: &ProviderSettings,
    next: &ProviderSettings,
) -> Result<Vec<&'static str>, ProviderError> {
    let endpoints = [
        ("openai", &current.openai_base_url, &next.openai_base_url),
        (
            "anthropic",
            &current.anthropic_base_url,
            &next.anthropic_base_url,
        ),
        (
            QWEN_IMAGE_PROVIDER_ID,
            &current.qwen_image_base_url,
            &next.qwen_image_base_url,
        ),
    ];
    let mut removed = Vec::new();
    for (provider_id, old, new) in endpoints {
        if old != new && credentials.configured(provider_id)? {
            credentials.delete(provider_id)?;
            removed.push(provider_id);
        }
    }
    save_provider_settings(path, next)?;
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, sync::Mutex};

    use super::*;

    /// Holds the ids of the saved keys and can refuse to remove one.
    struct Vault {
        saved: Mutex<BTreeSet<String>>,
        refuse_removal: bool,
    }

    impl Vault {
        /// Starts with a key for each provider whose endpoint can be changed, and one search key.
        fn full(refuse_removal: bool) -> Self {
            let ids = ["openai", "anthropic", "qwen-image", "brave"];
            Self {
                saved: Mutex::new(ids.map(String::from).into()),
                refuse_removal,
            }
        }

        /// Lists the ids that still have a key, in alphabetical order.
        fn ids(&self) -> Vec<String> {
            self.saved.lock().unwrap().iter().cloned().collect()
        }
    }

    impl CredentialStore for Vault {
        fn configured(&self, provider_id: &str) -> Result<bool, ProviderError> {
            Ok(self.saved.lock().unwrap().contains(provider_id))
        }

        fn unlocked(&self, provider_id: &str) -> Result<bool, ProviderError> {
            self.configured(provider_id)
        }

        fn biometric_protected(&self) -> bool {
            false
        }

        fn get(&self, _provider_id: &str) -> Result<Option<String>, ProviderError> {
            panic!("saving settings must not read a key")
        }

        fn set(&self, _provider_id: &str, _api_key: &str) -> Result<(), ProviderError> {
            panic!("saving settings must not store a key")
        }

        fn delete(&self, provider_id: &str) -> Result<(), ProviderError> {
            if self.refuse_removal {
                return Err(ProviderError::internal("unlock cancelled", None));
            }
            assert!(
                self.saved.lock().unwrap().remove(provider_id),
                "an absent key needs no unlock prompt"
            );
            Ok(())
        }
    }

    /// Returns default settings with every remote endpoint moved to another server.
    fn moved() -> ProviderSettings {
        ProviderSettings {
            openai_base_url: "https://gateway.example/v1/".into(),
            anthropic_base_url: "https://gateway.example/anthropic/".into(),
            qwen_image_base_url: "https://workspace.ap-southeast-1.maas.aliyuncs.com/api/v1/"
                .into(),
            ..ProviderSettings::default()
        }
    }

    /// Returns a settings path in a folder of its own.
    fn settings_path() -> std::path::PathBuf {
        std::env::temp_dir()
            .join(format!("bottie-key-endpoints-{}", uuid::Uuid::new_v4()))
            .join("settings.json")
    }

    #[test]
    fn only_the_key_of_a_changed_endpoint_is_removed() {
        let current = ProviderSettings::default();
        let vault = Vault::full(false);
        let path = settings_path();
        let mut next = current.clone();
        next.ollama_base_url = "http://localhost:9999/".into();
        next.web_enabled = !current.web_enabled;
        let removed = save_settings_without_stale_keys(&path, &vault, &current, &next).unwrap();
        assert!(removed.is_empty());
        assert_eq!(vault.ids(), ["anthropic", "brave", "openai", "qwen-image"]);

        next.openai_base_url = moved().openai_base_url;
        let removed = save_settings_without_stale_keys(&path, &vault, &current, &next).unwrap();
        assert_eq!(removed, ["openai"]);
        assert_eq!(vault.ids(), ["anthropic", "brave", "qwen-image"]);

        // The key of `openai` is gone already, so only the other two are removed.
        let removed = save_settings_without_stale_keys(&path, &vault, &current, &moved()).unwrap();
        assert_eq!(removed, ["anthropic", "qwen-image"]);
        assert_eq!(vault.ids(), ["brave"]);
    }

    #[test]
    fn a_refused_removal_leaves_the_old_endpoint_in_place() {
        let path = settings_path();
        let vault = Vault::full(true);
        let current = ProviderSettings::default();
        save_settings_without_stale_keys(&path, &vault, &current, &moved()).unwrap_err();
        assert!(!path.exists(), "the new endpoint must not be saved");
        assert_eq!(vault.ids().len(), 4);
    }
}
