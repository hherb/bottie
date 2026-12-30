/** The order in which Settings stores provider settings and API keys. */

import {
  updateProviderCredential,
  updateProviderSettings,
  type CredentialProviderId,
  type ProviderCredentialStatus,
  type ProviderSettings,
} from "./inference";

/** The API key typed for each service, and whether the user pressed Remove. */
export type CredentialChanges = {
  drafts: Record<CredentialProviderId, string>;
  removals: Record<CredentialProviderId, boolean>;
};

/**
 * Saves the settings, then each changed key.
 *
 * `onsaved` gets the saved settings even when a key cannot be stored. Otherwise the page would keep the settings
 * from before, and its next save, for example of the Web toggle, would write a changed endpoint back.
 */
export async function saveSettingsThenKeys(
  settings: ProviderSettings,
  { drafts, removals }: CredentialChanges,
  onkeysaved: (status: ProviderCredentialStatus) => void,
  onsaved: (settings: ProviderSettings) => Promise<void>,
): Promise<void> {
  const saved = await updateProviderSettings(settings);
  try {
    for (const providerId of Object.keys(drafts) as CredentialProviderId[]) {
      const apiKey = drafts[providerId].trim();
      if (!apiKey && !removals[providerId]) continue;
      onkeysaved(await updateProviderCredential(providerId, apiKey || null, removals[providerId]));
    }
  } finally {
    await onsaved(saved);
  }
}
