/** Words for the state of one saved API key in Settings. */

import type { ProviderCredentialStatus } from "./inference";

/** What the line under an API-key field depends on. */
export type CredentialFieldState = {
  credential: Pick<ProviderCredentialStatus, "configured" | "unlocked" | "biometricProtected" | "held">;
  /** The key being typed, empty when none is. */
  draft: string;
  /** Whether the user pressed Remove. */
  remove: boolean;
  /** Whether the draft endpoint differs from the one the saved key is for. */
  endpointChanged: boolean;
};

/** Spells a URL the way the native side stores it: trimmed, normalized, with a trailing slash. */
function normalizedEndpoint(value: string): string {
  try {
    const url = new URL(value.trim());
    if (!url.pathname.endsWith("/")) url.pathname += "/";
    return url.href;
  } catch {
    return value.trim();
  }
}

/**
 * Tells whether saving the draft endpoint removes the key of the saved one (#348).
 *
 * The native side decides that by itself when it saves; this only lets Settings say so beforehand.
 */
export function endpointChanged(saved: string, draft: string): boolean {
  return normalizedEndpoint(saved) !== normalizedEndpoint(draft);
}

/** Describes what is stored for one key and what saving will do to it. */
export function credentialStatusText({ credential, draft, remove, endpointChanged }: CredentialFieldState): string {
  if (remove) return "Credential will be removed when saved.";
  if (draft) return "Replacement key will be stored securely when saved.";
  if (!credential.configured) return "No credential configured.";
  if (endpointChanged) {
    return "The saved key is for the previous endpoint and will be removed when saved. Enter a key for the new one.";
  }
  if (credential.held) {
    return "Not used: the settings file was damaged, so the server this key is for is unknown. Check the endpoint and enter the key again.";
  }
  if (!credential.biometricProtected) return "Credential configured in the OS vault.";
  return credential.unlocked
    ? "Touch ID verified; credential unlocked for this Bottie session."
    : "Protected by Touch ID; Bottie unlocks saved credentials together at app start.";
}
