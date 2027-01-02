import { describe, expect, it } from "vitest";

import { credentialStatusText, endpointChanged, keyEndpointChanged } from "./credential-status";

describe("endpointChanged", () => {
  it("ignores spellings that the native side normalizes to the saved endpoint", () => {
    const saved = "https://gateway.example/v1/";
    for (const same of [saved, " https://gateway.example/v1 ", "https://GATEWAY.example:443/v1"]) {
      expect(endpointChanged(saved, same)).toBe(false);
    }
    expect(endpointChanged("", "")).toBe(false);
  });

  it("sees another server, another path and a draft that is no URL", () => {
    const saved = "https://gateway.example/v1/";
    for (const other of ["https://other.example/v1/", "https://gateway.example/v2/", "https://", ""]) {
      expect(endpointChanged(saved, other)).toBe(true);
    }
    expect(endpointChanged("", "https://gateway.example/")).toBe(true);
  });
});

describe("credentialStatusText", () => {
  const configured = { configured: true, unlocked: true, biometricProtected: true, held: false };
  const idle = { credential: configured, draft: "", remove: false, endpointChanged: false };

  it("warns that a changed endpoint loses the saved key (#348)", () => {
    expect(credentialStatusText({ ...idle, endpointChanged: true })).toBe(
      "The saved key is for the previous endpoint and will be removed when saved. Enter a key for the new one.",
    );
  });

  it("does not warn when there is no key to lose or the user already decided", () => {
    const changed = { ...idle, endpointChanged: true };
    const none = { configured: false, unlocked: false, biometricProtected: true, held: false };
    expect(credentialStatusText({ ...changed, credential: none })).toBe("No credential configured.");
    expect(credentialStatusText({ ...changed, draft: "new-key" })).toContain("Replacement key");
    expect(credentialStatusText({ ...changed, remove: true })).toBe("Credential will be removed when saved.");
  });

  // The save trims the key, so blanks store none and the saved key still goes with its endpoint.
  it("treats a key of only blanks as no key", () => {
    expect(credentialStatusText({ ...idle, draft: "  ", endpointChanged: true })).toContain("previous endpoint");
    expect(credentialStatusText({ ...idle, draft: "  " })).toContain("Touch ID verified");
  });

  it("says that a held key must be entered again (#358)", () => {
    const held = { ...idle, credential: { ...configured, held: true } };
    expect(credentialStatusText(held)).toBe(
      "Not used: the settings file was damaged or missing, so the server this key is for is unknown. Check the endpoint and enter the key again.",
    );
    // Nobody knows that the key is for the previous endpoint, which is the built-in one here.
    const moved = credentialStatusText({ ...held, endpointChanged: true });
    expect(moved).toContain("server this key is for is unknown");
    expect(moved).toContain("will be removed when saved");
    // The endpoint matters most while the key is typed.
    expect(credentialStatusText({ ...held, draft: "new-key" })).toContain("Check the endpoint");
    expect(credentialStatusText({ ...held, remove: true })).toBe("Credential will be removed when saved.");
  });

  it("describes a saved key by how it is protected", () => {
    const text = (credential: typeof configured) => credentialStatusText({ ...idle, credential });
    expect(text(configured)).toContain("Touch ID verified");
    expect(text({ ...configured, unlocked: false })).toContain("Protected by Touch ID");
    expect(text({ ...configured, biometricProtected: false })).toBe("Credential configured in the OS vault.");
  });
});

describe("keyEndpointChanged", () => {
  const saved = {
    openaiBaseUrl: "https://openai.example/v1/",
    anthropicBaseUrl: "https://anthropic.example/",
    qwenImageBaseUrl: "https://qwen.example/",
  };
  const services = ["openai", "anthropic", "qwen-image"] as const;

  // A mix-up of two services would remove a key without the warning, or warn about a key that stays (#364).
  it.each([
    ["openai", { ...saved, openaiBaseUrl: "https://other.example/v1/" }],
    ["anthropic", { ...saved, anthropicBaseUrl: "https://other.example/" }],
    ["qwen-image", { ...saved, qwenImageBaseUrl: "https://other.example/" }],
  ] as const)("warns for the key of %s only when its own endpoint is the changed one", (changed, draft) => {
    for (const service of services) expect(keyEndpointChanged(saved, draft, service)).toBe(service === changed);
  });

  it("sees no change in another spelling of the saved endpoints", () => {
    const draft = { ...saved, openaiBaseUrl: " https://openai.example/v1 " };
    for (const service of services) expect(keyEndpointChanged(saved, draft, service)).toBe(false);
  });
});
