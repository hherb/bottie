/** The order in which Settings stores provider settings and API keys. */

import {
  providerErrorFromUnknown,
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
 * from before, and its next save, for example of the Web toggle, would write a changed endpoint back. That call is
 * not awaited after a failure: it may look for models, which would hold the error back. Its second argument tells
 * whether every key change was stored; the usual reason for `false` is an unlock prompt that the user cancelled.
 */
export async function saveSettingsThenKeys(
  settings: ProviderSettings,
  { drafts, removals }: CredentialChanges,
  onkeysaved: (status: ProviderCredentialStatus) => void,
  onsaved: (settings: ProviderSettings, keysSaved: boolean) => Promise<void>,
): Promise<void> {
  const saved = await updateProviderSettings(settings);
  try {
    for (const providerId of Object.keys(drafts) as CredentialProviderId[]) {
      const apiKey = drafts[providerId].trim();
      if (!apiKey && !removals[providerId]) continue;
      onkeysaved(await updateProviderCredential(providerId, apiKey || null, removals[providerId]));
    }
  } catch (error) {
    void onsaved(saved, false);
    const cause = providerErrorFromUnknown(error);
    throw { ...cause, message: `The settings were saved, but not every API key change was. ${cause.message}` };
  }
  await onsaved(saved, true);
}
