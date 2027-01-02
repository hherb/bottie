import { beforeEach, expect, it, vi } from "vitest";

const inference = vi.hoisted(() => ({ discoverModels: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ isTauri: () => true }));
vi.mock("#lib/inference.ts", async (importOriginal) => ({
  ...(await importOriginal<typeof import("#lib/inference.ts")>()),
  discoverModels: inference.discoverModels,
}));

import type { ProviderId } from "#lib/inference.ts";
import { DEFAULT_PROVIDER_SETTINGS } from "#lib/presentation.ts";
import { ProviderSelectionState, type ProviderSelectionHost } from "./provider-selection-state.svelte";

const saved = { ...DEFAULT_PROVIDER_SETTINGS, openaiBaseUrl: "https://gateway.example/v1/" };

/** A provider state with `providerId` selected, on a page that only remembers tool preferences. */
function selected(providerId: ProviderId): ProviderSelectionState {
  const page = { tools: { restore: vi.fn() }, email: { configured: false } } as unknown as ProviderSelectionHost;
  const state = new ProviderSelectionState(page);
  state.selectedProviderId = providerId;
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
    await state.applyProviderSettings(saved, false);

    expect(state.providerSettings).toEqual(saved);
    expect(inference.discoverModels).not.toHaveBeenCalled();
  },
);

it("still looks for the models of a local provider after a key change failed", async () => {
  const state = selected("ollama");
  await state.applyProviderSettings(saved, false);

  expect(inference.discoverModels).toHaveBeenCalledWith("ollama");
});
