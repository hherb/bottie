//! Holds back saved API keys whose endpoint was lost with a damaged (#358) or missing (#365) settings file.
//!
//! The vault does not record which endpoint a key is for; only the settings file does. Without a usable one, Bottie
//! starts with the default endpoints, and the key of a gateway would go to them. So these keys are held: nothing can
//! read one until the user enters it again or removes it.

use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use crate::{
    atomic_file::replace_file,
    credentials::CredentialStore,
    diagnostics::with_cause,
    image_generation::QWEN_IMAGE_PROVIDER_ID,
    inference::{
        OllamaProvider, OmlxProvider, ProviderError, ProviderSettings, load_provider_settings,
    },
    provider_registry::ProviderSet,
};

/// Providers with an endpoint in the settings file, so their key is for one server only.
///
/// `save_settings_without_stale_keys` has the same list, with the field of each endpoint.
/// Localmail is not here: without a readable connection it has no server to send a key to.
const ENDPOINT_PROVIDERS: [&str; 3] = ["openai", "anthropic", QWEN_IMAGE_PROVIDER_ID];

/// The credential vault, with the keys that must not be used kept back.
pub(crate) struct HeldKeyStore {
    vault: Arc<dyn CredentialStore>,
    /// The file that keeps the held ids across restarts, as a JSON list.
    path: PathBuf,
    held: Mutex<BTreeSet<String>>,
    /// Why that file could not be read at the start.
    unreadable: Option<io::ErrorKind>,
}

impl HeldKeyStore {
    /// Opens the vault with the keys that an earlier start held and the user has not entered again.
    ///
    /// A list that cannot be read holds every key it could name, because one of them may be on it.
    pub(crate) fn open(vault: Arc<dyn CredentialStore>, path: PathBuf) -> Self {
        let list = fs::read(&path).and_then(|list| Ok(serde_json::from_slice(&list)?));
        let (held, unreadable) = match list {
            Ok(held) => (held, None),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (BTreeSet::new(), None),
            Err(error) => (endpoint_providers(), Some(error.kind())),
        };
        Self {
            vault,
            path,
            held: Mutex::new(held),
            unreadable,
        }
    }

    /// Holds every key that is for a changeable endpoint, also when the list cannot be stored.
    fn hold_all(&self) -> io::Result<()> {
        let mut held = self.ids();
        *held = endpoint_providers();
        self.store(&held)
    }

    /// Lets a key be used again, after the vault has replaced or removed it.
    fn release(&self, provider_id: &str) -> Result<(), ProviderError> {
        let mut held = self.ids();
        let mut rest = held.clone();
        if !rest.remove(provider_id) {
            return Ok(());
        }
        // The file goes first. Otherwise this key would work now and be held again at the next start.
        self.store(&rest).map_err(|error| {
            ProviderError::internal(
                "The API key was changed, but Bottie could not note that it may be used. Enter it again.",
                Some(error.to_string()),
            )
        })?;
        *held = rest;
        Ok(())
    }

    /// Writes the list of held ids.
    fn store(&self, held: &BTreeSet<String>) -> io::Result<()> {
        replace_file(&self.path, &serde_json::to_vec(held)?)
    }

    /// Returns the held ids. Each change is one assignment, so a poisoned lock is still usable.
    fn ids(&self) -> MutexGuard<'_, BTreeSet<String>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Returns the ids of `ENDPOINT_PROVIDERS` as a set of held ids.
fn endpoint_providers() -> BTreeSet<String> {
    ENDPOINT_PROVIDERS.map(String::from).into()
}

impl CredentialStore for HeldKeyStore {
    fn configured(&self, provider_id: &str) -> Result<bool, ProviderError> {
        self.vault.configured(provider_id)
    }

    fn unlocked(&self, provider_id: &str) -> Result<bool, ProviderError> {
        self.vault.unlocked(provider_id)
    }

    fn biometric_protected(&self) -> bool {
        self.vault.biometric_protected()
    }

    fn held(&self, provider_id: &str) -> bool {
        self.ids().contains(provider_id)
    }

    fn get(&self, provider_id: &str) -> Result<Option<String>, ProviderError> {
        if self.held(provider_id) && self.vault.configured(provider_id)? {
            return Err(ProviderError::invalid_request(concat!(
                "The settings file was damaged or missing, so Bottie does not know which server the saved API key ",
                "is for. ",
                "Check the endpoint in Settings. Enter the key again there.",
            )));
        }
        self.vault.get(provider_id)
    }

    fn set(&self, provider_id: &str, api_key: &str) -> Result<(), ProviderError> {
        self.vault.set(provider_id, api_key)?;
        self.release(provider_id)
    }

    fn delete(&self, provider_id: &str) -> Result<(), ProviderError> {
        self.vault.delete(provider_id)?;
        // There is no key left to hold. If the list cannot be written, `set` tries again and reports it.
        let _ = self.release(provider_id);
        Ok(())
    }
}

/// What each diagnostic of this module says about the keys.
const HELD_UNTIL: &str = concat!(
    " The saved OpenAI, Anthropic and Qwen Image keys are held until they are entered again or ",
    "removed.",
);

/// What the app starts with, and what the user should be told about it.
pub(crate) struct StartSettings {
    pub(crate) providers: ProviderSet,
    /// Says for Recent diagnostics which file could not be used and why.
    pub(crate) problem: Option<String>,
    /// The settings were lost with an unusable file, and the user has not finished the setup since (#367).
    pub(crate) reset: bool,
}

/// Loads the providers the app starts with.
///
/// When the settings file cannot be used, these are the built-in ones, the keys are held, and the old file is kept
/// under another name, because the next save would replace it. A missing file is an ordinary first start, but the keys
/// are held all the same: that asks nothing of the vault here, and without a saved key a hold has no effect.
pub(crate) fn providers_at_start(path: &Path, keys: &HeldKeyStore) -> StartSettings {
    let missing = fs::metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound);
    let unusable = path.with_extension("json.unusable");
    let error = match load_provider_settings(path)
        .and_then(|settings| ProviderSet::from_settings(&settings))
    {
        Ok(providers) => {
            let mut problem = keys.unreadable.map(|kind| {
                format!("The list of held API keys could not be read: {kind}.{HELD_UNTIL}")
            });
            if missing && let Err(error) = keys.hold_all() {
                // A list that cannot be read holds the keys at each start, so its cause is the one to tell.
                problem.get_or_insert_with(|| {
                    format!(
                        "There is no settings file.{HELD_UNTIL} The hold could not be stored: {}.",
                        error.kind()
                    )
                });
            }
            let reset = !providers.settings.setup_completed && unusable.exists();
            return StartSettings {
                providers,
                problem,
                reset,
            };
        }
        Err(error) => error,
    };
    let mut problem = with_cause(&error);
    problem += " Bottie started with the built-in settings.";
    problem += HELD_UNTIL;
    problem += &match keys.hold_all() {
        // shortcut: this hold ends with the app if the settings are saved in the meantime. Storing it again with each
        // settings save would close that, if it is ever seen. The damaged file stays, so that without a save the next
        // start holds the keys again.
        Err(error) => format!(" The hold could not be stored: {}.", error.kind()),
        Ok(()) => match fs::rename(path, unusable) {
            Ok(()) => " The old settings file was kept as providers.json.unusable.".into(),
            Err(error) => format!(
                " The old settings file could not be kept: {}.",
                error.kind()
            ),
        },
    };
    let built_in = ProviderSet {
        omlx: OmlxProvider::new().expect("the built-in oMLX configuration must be valid"),
        ollama: OllamaProvider::new().expect("the built-in Ollama configuration must be valid"),
        settings: ProviderSettings::default(),
    };
    StartSettings {
        providers: built_in,
        problem: Some(problem),
        reset: true,
    }
}

#[cfg(test)]
#[path = "held_keys_tests.rs"]
mod tests;
