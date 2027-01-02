/** What the page does with saved provider settings, depending on whether every API key change was stored. */

import { beforeEach, expect, it, vi } from "vitest";

const inference = vi.hoisted(() => ({ discoverModels: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ isTauri: () => true }));
vi.mock("#lib/inference.ts", async (importOriginal) => ({
  ...(await importOriginal<typeof import("#lib/inference.ts")>()),
  discoverModels: inference.discoverModels,
}));

import type { ModelInfo, ProviderId } from "#lib/inference.ts";
import { DEFAULT_PROVIDER_SETTINGS } from "#lib/presentation.ts";
import { ProviderSelectionState, type ProviderSelectionHost } from "./provider-selection-state.svelte";

const saved = { ...DEFAULT_PROVIDER_SETTINGS, openaiBaseUrl: "https://gateway.example/v1/", webEnabled: true };
const listed = { providerId: "openai", modelId: "gpt-listed" } as ModelInfo;

/** A provider state with `providerId` selected and one model listed, on a page that only remembers tool preferences. */
function selected(providerId: ProviderId | ""): ProviderSelectionState {
  const page = { tools: { restore: vi.fn() }, email: { configured: false } } as unknown as ProviderSelectionHost;
  const state = new ProviderSelectionState(page);
  state.selectedProviderId = providerId;
  state.models = [listed];
  state.selectedModelKey = "openai:gpt-listed";
  state.providerStatus = "available";
  return state;
}

beforeEach(() => {
  inference.discoverModels.mockReset().mockResolvedValue([]);
});

it("looks for models when the settings and every key were saved", async () => {
  const state = selected("openai");
  await state.applyProviderSettings(saved, true);

  expect(state.providerSettings).toEqual(saved);
  expect(inference.discoverModels).toHaveBeenCalledWith("openai");
});

// Looking for models reads the key of a cloud provider, which asks to unlock the vault again (#364).
it.each(["openai", "anthropic"] as const)(
  "takes the settings without looking for %s models after a key change failed",
  async (providerId) => {
    const state = selected(providerId);
    state.providerSettings = { ...saved, webEnabled: false };
    await state.applyProviderSettings(saved, false);

    expect(state.providerSettings).toEqual(saved);
    expect(inference.discoverModels).not.toHaveBeenCalled();
    // The endpoint is the saved one, so its model list still holds.
    expect(state.models).toEqual([listed]);
    expect(state.providerStatus).toBe("available");
  },
);

// Saving another endpoint removed the key of the old one (#348), so the old list is of no use.
it("drops the models of a cloud provider whose endpoint changed when a key change failed", async () => {
  const state = selected("openai");
  await state.applyProviderSettings(saved, false);

  expect(inference.discoverModels).not.toHaveBeenCalled();
  expect(state.models).toEqual([]);
  expect(state.selectedModelKey).toBe("");
  expect(state.providerStatus).toBe("offline");
  expect(state.providerError).toMatchObject({ retryable: true, message: expect.stringContaining("endpoint changed") });
});

it("keeps the models of a cloud provider when only another provider's endpoint changed", async () => {
  const state = selected("anthropic");
  await state.applyProviderSettings(saved, false);

  expect(state.models).toEqual([listed]);
  expect(state.providerError).toBeNull();
});

it("still looks for the models of a local provider after a key change failed", async () => {
  const state = selected("ollama");
  await state.applyProviderSettings(saved, false);

  expect(inference.discoverModels).toHaveBeenCalledWith("ollama");
});

// Without a provider only the local ones are asked, and the page has no model to offer otherwise.
it("still looks for models after a key change failed when no provider is selected", async () => {
  const state = selected("");
  await state.applyProviderSettings(saved, false);

  expect(inference.discoverModels).toHaveBeenCalledWith(undefined);
});
