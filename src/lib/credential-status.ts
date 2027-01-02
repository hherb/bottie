/** Words for the state of one saved API key in Settings. */

import type { ProviderCredentialStatus, ProviderSettings } from "./inference";

/** What the line under an API-key field depends on. */
export type CredentialFieldState = {
  credential: Pick<ProviderCredentialStatus, "configured" | "unlocked" | "biometricProtected" | "held">;
  /** The key being typed, empty or blank when none is. */
  draft: string;
  /** Whether the user pressed Remove. */
  remove: boolean;
  /** Whether the draft endpoint differs from the saved one. */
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

/** The settings that say where the key of a service is sent. */
type KeyEndpoints = Pick<ProviderSettings, "openaiBaseUrl" | "anthropicBaseUrl" | "qwenImageBaseUrl">;

/** Names the setting that holds the endpoint of each service with a saved key and an endpoint of its own. */
const KEY_ENDPOINT_SETTING = {
  openai: "openaiBaseUrl",
  anthropic: "anthropicBaseUrl",
  "qwen-image": "qwenImageBaseUrl",
} as const satisfies Record<string, keyof KeyEndpoints>;

/**
 * Tells whether saving `draft` over `saved` removes the key of one service (#348).
 *
 * The service picks its setting here, in one place, so that Settings cannot compare the endpoints of two services.
 */
export function keyEndpointChanged(
  saved: KeyEndpoints,
  draft: KeyEndpoints,
  service: keyof typeof KEY_ENDPOINT_SETTING,
): boolean {
  const setting = KEY_ENDPOINT_SETTING[service];
  return endpointChanged(saved[setting], draft[setting]);
}

/** Describes what is stored for one key and what saving will do to it. */
export function credentialStatusText({ credential, draft, remove, endpointChanged }: CredentialFieldState): string {
  if (remove) return "Credential will be removed when saved.";
  const typed = draft.trim();
  if (typed && credential.held && !endpointChanged) {
    return "Check the endpoint: the key will be sent there. It will be stored securely when saved.";
  }
  if (typed) return "Replacement key will be stored securely when saved.";
  if (!credential.configured) return "No credential configured.";
  if (credential.held) {
    const next = endpointChanged
      ? "It will be removed when saved. Enter the key for the new endpoint."
      : "Check the endpoint and enter the key again.";
    return `Not used: the settings file was damaged or missing, so the server this key is for is unknown. ${next}`;
  }
  if (endpointChanged) {
    return "The saved key is for the previous endpoint and will be removed when saved. Enter a key for the new one.";
  }
  if (!credential.biometricProtected) return "Credential configured in the OS vault.";
  return credential.unlocked
    ? "Touch ID verified; credential unlocked for this Bottie session."
    : "Protected by Touch ID; Bottie unlocks saved credentials together at app start.";
}
