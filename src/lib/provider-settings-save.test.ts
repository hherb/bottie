import { beforeEach, expect, it, vi } from "vitest";

const inference = vi.hoisted(() => ({ updateProviderCredential: vi.fn(), updateProviderSettings: vi.fn() }));
vi.mock("./inference", async (original) => ({ ...(await original<object>()), ...inference }));

import { DEFAULT_PROVIDER_SETTINGS } from "./presentation";
import { saveSettingsThenKeys } from "./provider-settings-save";

const NO_REMOVALS = { openai: false, anthropic: false, brave: false, exa: false, "qwen-image": false };
const drafts = { openai: " new-key ", anthropic: "", brave: "", exa: "", "qwen-image": "" };
const saved = { ...DEFAULT_PROVIDER_SETTINGS, openaiBaseUrl: "https://gateway.example/v1/" };

beforeEach(() => {
  inference.updateProviderSettings.mockReset().mockResolvedValue(saved);
  inference.updateProviderCredential.mockReset().mockImplementation(async (providerId) => ({ providerId }));
});

it("stores only the changed keys, after the settings", async () => {
  const onkeysaved = vi.fn();
  const removals = { ...NO_REMOVALS, exa: true };
  const onsaved = vi.fn(async () => {});
  await saveSettingsThenKeys(saved, { drafts, removals }, onkeysaved, onsaved);

  expect(onsaved).toHaveBeenCalledWith(saved, true);

  expect(inference.updateProviderCredential.mock.calls).toEqual([
    ["openai", "new-key", false],
    ["exa", null, true],
  ]);
  expect(onkeysaved).toHaveBeenCalledTimes(2);
  const order = (mock: typeof inference.updateProviderSettings) => mock.mock.invocationCallOrder[0];
  expect(order(inference.updateProviderSettings)).toBeLessThan(order(inference.updateProviderCredential));
});

it("reports the saved settings although a key could not be stored, and still fails", async () => {
  // Looking for models at the new endpoint must not hold the error back.
  const onsaved = vi.fn(() => new Promise<void>(() => {}));
  inference.updateProviderCredential.mockRejectedValue(new Error("unlock cancelled"));

  await expect(saveSettingsThenKeys(saved, { drafts, removals: NO_REMOVALS }, vi.fn(), onsaved)).rejects.toMatchObject({
    message: "The settings were saved, but not every API key change was. unlock cancelled",
  });
  expect(onsaved).toHaveBeenCalledWith(saved, false);
});

it("reports nothing when the settings themselves were refused", async () => {
  const onsaved = vi.fn(async () => {});
  inference.updateProviderSettings.mockRejectedValue(new Error("refused"));

  await expect(saveSettingsThenKeys(saved, { drafts, removals: NO_REMOVALS }, vi.fn(), onsaved)).rejects.toThrow();
  expect(onsaved).not.toHaveBeenCalled();
  expect(inference.updateProviderCredential).not.toHaveBeenCalled();
});
