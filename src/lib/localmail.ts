/** Native Localmail connection and API-key authentication contracts. */
import { invoke, isTauri } from "@tauri-apps/api/core";

import { providerErrorFromUnknown } from "./inference";

/** Secret-free saved Localmail connection and vault availability. */
export type LocalmailConnectionStatus = {
  origin: string | null;
  certificateSha256: string | null;
  credentialConfigured: boolean;
  credentialUnlocked: boolean;
  biometricProtected: boolean;
};

/** Confirms that Email may be offered without retrieving connector trust or credential material. */
export function localmailToolsConfigured(status: LocalmailConnectionStatus): boolean {
  return Boolean(status.origin && status.certificateSha256 && status.credentialConfigured);
}

/** Server identity and leaf fingerprint returned before trust confirmation. */
export type LocalmailProbeResult = {
  origin: string;
  apiMajor: number;
  apiMinor: number;
  serverVersion: string;
  certificateSha256: string;
};

/** Result of the pinned identity and optional authentication probe. */
export type LocalmailConnectionTest = {
  origin: string;
  serverVersion: string;
  authenticatedAs: string | null;
  elapsedMs: number;
  message: string;
};

/** Explains whether a successful authentication probe used a saved or still-draft API key. */
export function localmailConnectionTestMessage(
  result: LocalmailConnectionTest,
  testedDraftKey: boolean,
  savedCredentialConfigured: boolean,
): string {
  const outcome = result.authenticatedAs
    ? `${result.message} Signed in as ${result.authenticatedAs}. ${result.elapsedMs} ms.`
    : `${result.message} ${result.elapsedMs} ms.`;
  if (testedDraftKey) {
    if (savedCredentialConfigured) {
      return `${outcome} Save this connection before Email uses the tested replacement API key.`;
    }
    return `${outcome} Save this connection before enabling Email; the tested API key is not in the credential vault yet.`;
  }
  if (result.authenticatedAs) return `${outcome} The saved vault API key is ready for Email.`;
  return outcome;
}

/** Reads Localmail settings without returning any credential value. */
export async function getLocalmailConnectionStatus(): Promise<LocalmailConnectionStatus> {
  if (!isTauri()) throw new Error("Localmail setup requires the native Bottie application.");
  return invoke<LocalmailConnectionStatus>("get_localmail_connection_status");
}

/** Inspects one HTTPS server identity and certificate without persisting trust. */
export async function probeLocalmailConnection(origin: string): Promise<LocalmailProbeResult> {
  if (!isTauri()) throw new Error("Localmail setup requires the native Bottie application.");
  return invoke<LocalmailProbeResult>("probe_localmail_connection", { draft: { origin } });
}

/** Persists confirmed trust and optionally replaces or removes the vault API key. */
export async function updateLocalmailConnection(
  origin: string,
  certificateSha256: string,
  apiKey: string | null,
  removeApiKey: boolean,
): Promise<LocalmailConnectionStatus> {
  if (!isTauri()) throw new Error("Localmail setup requires the native Bottie application.");
  return invoke<LocalmailConnectionStatus>("update_localmail_connection", {
    update: { origin, certificateSha256, apiKey, removeApiKey },
  });
}

/**
 * Saves the connection like `updateLocalmailConnection`. When that fails, `onstored` gets what is stored now before
 * the error is thrown: the new origin may be saved and the old key gone although a later step failed (#348).
 *
 * The error then says so when the connection is saved and only the key change is not. If what is stored cannot be
 * read either, `onstored` is not called and the error says that instead.
 */
export async function saveLocalmailConnection(
  origin: string,
  certificateSha256: string,
  apiKey: string | null,
  removeApiKey: boolean,
  onstored: (stored: LocalmailConnectionStatus) => void,
): Promise<LocalmailConnectionStatus> {
  try {
    return await updateLocalmailConnection(origin, certificateSha256, apiKey, removeApiKey);
  } catch (error) {
    const cause = providerErrorFromUnknown(error);
    const stored = await getLocalmailConnectionStatus().catch(() => null);
    if (!stored) {
      const unread = "What is stored now could not be read; open Settings again to see it.";
      throw { ...cause, message: `${cause.message} ${unread}` };
    }
    onstored(stored);
    const connectionSaved = stored.origin === origin && stored.certificateSha256 === certificateSha256;
    if (!connectionSaved || !(apiKey || removeApiKey)) throw error;
    throw { ...cause, message: `The connection is saved, but the API key change was not. ${cause.message}` };
  }
}

/** What the line under Localmail's API-key field depends on. */
export type LocalmailKeyFieldState = {
  /** Whether a key is saved in the vault. */
  configured: boolean;
  /** Whether the saved key is unlocked for this session. */
  unlocked: boolean;
  /** Whether the saved key needs Touch ID or the login password. */
  biometricProtected: boolean;
  /** The key being typed, empty or blank when none is. */
  draft: string;
  /** Whether the user pressed Remove. */
  remove: boolean;
  /** Whether the draft origin differs from the saved one, which removes the saved key (#348). */
  originChanged: boolean;
};

/** Describes what is stored for Localmail's key and what saving will do to it. */
export function localmailKeyStatusText(state: LocalmailKeyFieldState): string {
  if (state.remove) return "The saved API key will be removed when this connection is saved.";
  if (state.draft.trim()) {
    return "Save this connection or Save and reconnect to store the replacement API key in the operating-system credential vault.";
  }
  if (!state.configured) return "No API key is configured.";
  if (state.originChanged) {
    return "The saved API key is for the previous origin and will be removed when this connection is saved. Enter a key for the new one.";
  }
  if (!state.biometricProtected) return "An API key is configured in the operating-system credential vault.";
  return state.unlocked
    ? "The vault API key is unlocked for this Bottie session."
    : "The saved API key unlocks with Touch ID or your login password.";
}

/** Tests only server identity and API key authentication; no email endpoint is called. */
export async function testLocalmailConnection(
  origin: string,
  certificateSha256: string,
  apiKey: string | null,
): Promise<LocalmailConnectionTest> {
  if (!isTauri()) throw new Error("Localmail setup requires the native Bottie application.");
  return invoke<LocalmailConnectionTest>("test_localmail_connection", {
    draft: { origin, certificateSha256, apiKey },
  });
}
