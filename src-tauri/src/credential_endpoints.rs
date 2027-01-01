//! Writes the provider settings, and keeps a saved API key with the endpoint it was entered for (#348).

use std::path::{Path, PathBuf};

use tauri::async_runtime::{Mutex, RwLock};

use crate::{
    credentials::CredentialStore,
    image_generation::QWEN_IMAGE_PROVIDER_ID,
    inference::{ProviderError, ProviderSettings, save_provider_settings},
    provider_registry::ProviderSet,
};

/// Path of the provider settings file, behind the lock that every change of the settings holds (#363).
///
/// A change reads the active settings, writes the file and publishes the result. Two changes at once could put an old
/// endpoint back, and the key entered for the new one would go to it. The path is inside the lock, so nothing can write
/// the file without it. It is not the lock of the active settings: removing a key can wait for an unlock prompt, and
/// that must not hold up a chat with a local model. A save from the page replaces all settings, so the lock does not
/// help against a page that sends an old endpoint; `saveSettingsThenKeys` keeps the page up to date.
pub(crate) type SettingsFile = Mutex<PathBuf>;

/// Changes the active settings with `store`, which also writes them, and makes the result the active ones.
///
/// For changes that leave every endpoint alone. `replace_provider_settings` is for the others.
pub(crate) async fn change_provider_settings(
    file: &SettingsFile,
    active: &RwLock<ProviderSet>,
    store: impl FnOnce(&Path, ProviderSettings) -> Result<ProviderSettings, ProviderError>,
) -> Result<ProviderSettings, ProviderError> {
    let path = file.lock().await;
    let settings = active.read().await.settings();
    let settings = store(&path, settings)?;
    active.write().await.settings = settings.clone();
    Ok(settings)
}

/// Saves normalized provider settings and makes them the active ones.
///
/// Returns the providers whose saved key was removed because their endpoint changed.
pub(crate) async fn replace_provider_settings(
    file: &SettingsFile,
    credentials: &dyn CredentialStore,
    active: &RwLock<ProviderSet>,
    next: &ProviderSettings,
) -> Result<Vec<&'static str>, ProviderError> {
    let providers = ProviderSet::from_settings(next)?;
    let path = file.lock().await;
    let current = active.read().await.settings();
    let removed = save_settings_without_stale_keys(&path, credentials, &current, next)?;
    *active.write().await = providers;
    Ok(removed)
}

/// Saves normalized provider settings and removes the saved key of every endpoint they change.
///
/// No endpoint is stored beside a key, so without this a key would go to whatever server is saved
/// next. The keys go first: if the vault refuses, the old endpoints stay, and if a new key cannot
/// be stored afterwards, the new endpoint has none. A key that is removed is not put back when a
/// later step fails; the error names it. Returns the providers whose key was removed.
fn save_settings_without_stale_keys(
    path: &Path,
    credentials: &dyn CredentialStore,
    current: &ProviderSettings,
    next: &ProviderSettings,
) -> Result<Vec<&'static str>, ProviderError> {
    // `held_keys::ENDPOINT_PROVIDERS` names the same providers.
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
    let saved = endpoints
        .into_iter()
        .filter(|(_, old, new)| old != new)
        .try_for_each(|(provider_id, ..)| {
            if credentials.configured(provider_id)? {
                credentials.delete(provider_id)?;
                removed.push(provider_id);
            }
            Ok(())
        })
        .and_then(|()| save_provider_settings(path, next));
    match saved {
        Ok(()) => Ok(removed),
        Err(error) => Err(not_saved(error, &removed)),
    }
}

/// Says that the old settings stay, and which keys are gone all the same.
fn not_saved(mut error: ProviderError, removed: &[&str]) -> ProviderError {
    error.message = format!("The provider settings were not saved. {}", error.message);
    if !removed.is_empty() {
        error.message += &format!(" Enter the API key again for: {}.", removed.join(", "));
    }
    error
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, sync::Mutex};

    use futures_util::FutureExt;

    use super::{SettingsFile, *};
    use crate::inference::load_provider_settings;

    /// Holds the ids of the saved keys and can refuse to remove one of them.
    struct Vault {
        saved: Mutex<BTreeSet<String>>,
        refused: Option<&'static str>,
    }

    impl Vault {
        /// Starts with a key for each provider whose endpoint can be changed, and one search key.
        fn full(refused: Option<&'static str>) -> Self {
            let ids = ["openai", "anthropic", "qwen-image", "brave"];
            Self {
                saved: Mutex::new(ids.map(String::from).into()),
                refused,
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
            if self.refused == Some(provider_id) {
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
        let vault = Vault::full(None);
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
        assert_eq!(load_provider_settings(&path).unwrap(), moved());
    }

    #[test]
    fn a_save_compares_with_the_active_settings_and_then_replaces_them() {
        let vault = Vault::full(None);
        let path = settings_path();
        let file = SettingsFile::new(path.clone());
        let active = RwLock::new(ProviderSet::from_settings(&ProviderSettings::default()).unwrap());
        let save = |next: ProviderSettings| {
            tauri::async_runtime::block_on(async {
                let removed = replace_provider_settings(&file, &vault, &active, &next).await;
                assert_eq!(active.read().await.settings(), next);
                assert_eq!(load_provider_settings(&path).unwrap(), next);
                removed.unwrap()
            })
        };
        assert_eq!(save(moved()), ["openai", "anthropic", "qwen-image"]);
        assert_eq!(vault.ids(), ["brave"]);

        // A key stored for the new endpoint stays when the same settings are saved again.
        vault.saved.lock().unwrap().insert("openai".into());
        assert!(save(moved()).is_empty());
        assert_eq!(vault.ids(), ["brave", "openai"]);
    }

    #[test]
    fn a_change_waits_for_a_running_one_and_keeps_its_endpoint() {
        let path = settings_path();
        let file = SettingsFile::new(path.clone());
        let active = RwLock::new(ProviderSet::from_settings(&ProviderSettings::default()).unwrap());
        let select = |path: &Path, mut settings: ProviderSettings| {
            settings.last_provider_id = Some("ollama".into());
            save_provider_settings(path, &settings).map(|()| settings)
        };
        let vault = Vault::full(None);
        tauri::async_runtime::block_on(async {
            // Stands for a save of new endpoints that has read the old settings and not finished.
            let running = file.lock().await;
            let mut selection = Box::pin(change_provider_settings(&file, &active, select));
            let mut replaced = moved();
            replaced.web_enabled = true;
            let mut replacement =
                Box::pin(replace_provider_settings(&file, &vault, &active, &replaced));
            assert!((&mut selection).now_or_never().is_none());
            assert!((&mut replacement).now_or_never().is_none());
            *active.write().await = ProviderSet::from_settings(&moved()).unwrap();
            drop(running);

            assert_eq!(
                selection.await.unwrap().openai_base_url,
                moved().openai_base_url
            );
            // The endpoints were saved by the change before, so this save removes no key.
            assert!(replacement.await.unwrap().is_empty());
        });
        assert_eq!(vault.ids().len(), 4);
        assert_eq!(
            load_provider_settings(&path).unwrap().openai_base_url,
            moved().openai_base_url
        );
    }

    #[test]
    fn a_change_holds_the_lock_until_its_result_is_active() {
        let path = settings_path();
        let file = SettingsFile::new(path.clone());
        let active = RwLock::new(ProviderSet::from_settings(&ProviderSettings::default()).unwrap());
        let vault = Vault::full(None);
        let next = moved();
        tauri::async_runtime::block_on(async {
            // A reader keeps each change from making its result the active one.
            let reader = active.read().await;
            let mut change = Box::pin(change_provider_settings(&file, &active, |_, same| Ok(same)));
            assert!((&mut change).now_or_never().is_none());
            assert!(file.try_lock().is_err());
            drop(reader);
            change.await.unwrap();

            let reader = active.read().await;
            let mut change = Box::pin(replace_provider_settings(&file, &vault, &active, &next));
            assert!((&mut change).now_or_never().is_none());
            assert_eq!(load_provider_settings(&path).unwrap(), next);
            assert!(file.try_lock().is_err());
            drop(reader);
            change.await.unwrap();
        });
    }

    #[test]
    fn a_refused_removal_leaves_the_old_endpoint_active() {
        let file = SettingsFile::new(settings_path());
        let active = RwLock::new(ProviderSet::from_settings(&ProviderSettings::default()).unwrap());
        let vault = Vault::full(Some("openai"));
        tauri::async_runtime::block_on(async {
            let next = moved();
            let saved = replace_provider_settings(&file, &vault, &active, &next).await;
            assert!(saved.is_err());
            assert_eq!(active.read().await.settings(), ProviderSettings::default());
        });
    }

    #[test]
    fn a_refused_removal_leaves_the_old_endpoint_in_place() {
        let path = settings_path();
        let vault = Vault::full(Some("openai"));
        let current = ProviderSettings::default();
        let error =
            save_settings_without_stale_keys(&path, &vault, &current, &moved()).unwrap_err();
        assert!(!path.exists(), "the new endpoint must not be saved");
        assert_eq!(vault.ids().len(), 4);
        assert_eq!(
            error.message,
            "The provider settings were not saved. unlock cancelled"
        );
    }

    #[test]
    fn a_failed_save_names_the_keys_that_are_gone_already() {
        let current = ProviderSettings::default();
        let vault = Vault::full(Some("qwen-image"));
        let error = save_settings_without_stale_keys(&settings_path(), &vault, &current, &moved())
            .unwrap_err();
        assert_eq!(vault.ids(), ["brave", "qwen-image"]);
        assert!(
            error
                .message
                .ends_with("Enter the API key again for: openai, anthropic."),
            "{}",
            error.message
        );

        // A folder in the place of the file makes the write itself fail.
        let vault = Vault::full(None);
        let folder = std::env::temp_dir();
        let error =
            save_settings_without_stale_keys(&folder, &vault, &current, &moved()).unwrap_err();
        assert!(
            error.message.ends_with("openai, anthropic, qwen-image."),
            "{}",
            error.message
        );
    }
}
