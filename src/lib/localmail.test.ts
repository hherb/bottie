import { beforeEach, describe, expect, it, vi } from "vitest";

const native = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ isTauri: () => true, invoke: native.invoke }));

import {
  localmailConnectionTestMessage,
  localmailKeyStatusText,
  localmailToolsConfigured,
  saveLocalmailConnection,
  type LocalmailConnectionStatus,
  type LocalmailConnectionTest,
} from "./localmail";

/** Creates one secret-free Localmail status with focused overrides. */
function status(overrides: Partial<LocalmailConnectionStatus> = {}): LocalmailConnectionStatus {
  return {
    origin: "https://127.0.0.1:3000",
    certificateSha256: "a".repeat(64),
    credentialConfigured: true,
    credentialUnlocked: false,
    biometricProtected: true,
    ...overrides,
  };
}

describe("Localmail Email readiness", () => {
  it("requires saved pinned trust and a configured credential without requiring prior unlock", () => {
    expect(localmailToolsConfigured(status())).toBe(true);
    expect(localmailToolsConfigured(status({ credentialUnlocked: true }))).toBe(true);
    expect(localmailToolsConfigured(status({ origin: null }))).toBe(false);
    expect(localmailToolsConfigured(status({ certificateSha256: null }))).toBe(false);
    expect(localmailToolsConfigured(status({ credentialConfigured: false }))).toBe(false);
  });

  it("distinguishes a successful draft-key test from saved vault readiness", () => {
    const result: LocalmailConnectionTest = {
      origin: "https://127.0.0.1:3000",
      serverVersion: "1.0.0",
      authenticatedAs: "tester@example.com",
      elapsedMs: 12,
      message: "Connection and authentication succeeded.",
    };

    expect(localmailConnectionTestMessage(result, true, false)).toContain(
      "Save this connection before enabling Email; the tested API key is not in the credential vault yet.",
    );
    expect(localmailConnectionTestMessage(result, true, true)).toContain(
      "Save this connection before Email uses the tested replacement API key.",
    );
    expect(localmailConnectionTestMessage(result, false, true)).toContain(
      "The saved vault API key is ready for Email.",
    );
  });
});

describe("localmailKeyStatusText", () => {
  const stored = { configured: true, unlocked: false, biometricProtected: true };
  const idle = { ...stored, draft: "", remove: false, originChanged: false };

  it("warns that a saved key goes with the origin it was saved for (#348)", () => {
    expect(localmailKeyStatusText({ ...idle, originChanged: true })).toBe(
      "The saved API key is for the previous origin and will be removed when this connection is saved. Enter a key for the new one.",
    );
  });

  it("does not warn when no key is saved, or a new one is typed, or the key is removed anyway", () => {
    const changed = { ...idle, originChanged: true };
    for (const state of [
      { ...changed, configured: false },
      { ...changed, draft: "lmk_new" },
      { ...changed, remove: true },
    ]) {
      expect(localmailKeyStatusText(state)).not.toContain("previous origin");
    }
  });

  it("says how the saved key is protected while the origin is the saved one", () => {
    expect(localmailKeyStatusText(idle)).toBe("The saved API key unlocks with Touch ID or your login password.");
    expect(localmailKeyStatusText({ ...idle, unlocked: true })).toBe(
      "The vault API key is unlocked for this Bottie session.",
    );
    expect(localmailKeyStatusText({ ...idle, biometricProtected: false })).toBe(
      "An API key is configured in the operating-system credential vault.",
    );
    expect(localmailKeyStatusText({ ...idle, configured: false })).toBe("No API key is configured.");
  });

  it("says what saving does with a typed key and with a removal", () => {
    expect(localmailKeyStatusText({ ...idle, configured: false, draft: "lmk_new" })).toBe(
      "Save this connection or Save and reconnect to store the replacement API key in the operating-system credential vault.",
    );
    expect(localmailKeyStatusText({ ...idle, remove: true })).toBe(
      "The saved API key will be removed when this connection is saved.",
    );
  });

  // The save trims the key, so blanks store none and the saved key still goes with its origin.
  it("treats a key of only blanks as no key", () => {
    expect(localmailKeyStatusText({ ...idle, draft: "  ", originChanged: true })).toContain("previous origin");
    expect(localmailKeyStatusText({ ...idle, draft: "  ", configured: false })).toBe("No API key is configured.");
  });
});

describe("saveLocalmailConnection", () => {
  const origin = "https://mail.example:3000";
  const certificate = "a".repeat(64);
  const save = (onstored: (stored: LocalmailConnectionStatus) => void, apiKey: string | null = "lmk_new") =>
    saveLocalmailConnection(origin, certificate, apiKey, false, onstored);
  /** Fails the save with "vault refused" and answers the status read with `stored`. */
  const refuseSave = (stored: LocalmailConnectionStatus) =>
    native.invoke.mockImplementation(async (command: string) => {
      if (command === "update_localmail_connection") throw new Error("vault refused");
      return stored;
    });

  beforeEach(() => {
    native.invoke.mockReset();
  });

  it("returns the saved status and reports nothing else", async () => {
    const onstored = vi.fn();
    native.invoke.mockResolvedValue(status({ origin }));

    await expect(save(onstored)).resolves.toEqual(status({ origin }));
    expect(onstored).not.toHaveBeenCalled();
    expect(native.invoke).toHaveBeenCalledTimes(1);
    expect(native.invoke).toHaveBeenCalledWith("update_localmail_connection", {
      update: { origin, certificateSha256: certificate, apiKey: "lmk_new", removeApiKey: false },
    });
  });

  // The new origin may be saved and the old key gone although the new key could not be stored (#348).
  it("reports what is stored now before it fails", async () => {
    const onstored = vi.fn();
    const stored = status({ credentialConfigured: false });
    refuseSave(stored);

    await expect(save(onstored)).rejects.toMatchObject({ message: "vault refused" });
    expect(onstored).toHaveBeenCalledWith(stored);
  });

  // The native side saves the origin and the certificate before it touches the key.
  it("says that the connection is saved when only the key change failed", async () => {
    refuseSave(status({ origin, credentialConfigured: false }));

    await expect(save(vi.fn())).rejects.toMatchObject({
      message: "The connection is saved, but the API key change was not. vault refused",
    });
  });

  it("does not speak of a key change when none was asked for", async () => {
    refuseSave(status({ origin }));

    await expect(save(vi.fn(), null)).rejects.toMatchObject({ message: "vault refused" });
  });

  it("fails with the save's error, and says so, when what is stored cannot be read either", async () => {
    const onstored = vi.fn();
    native.invoke.mockImplementation(async (command: string) => {
      throw new Error(command === "update_localmail_connection" ? "vault refused" : "status unreadable");
    });

    await expect(save(onstored)).rejects.toMatchObject({
      message: "vault refused What is stored now could not be read; open Settings again to see it.",
    });
    expect(onstored).not.toHaveBeenCalled();
  });
});
