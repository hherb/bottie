import { render } from "svelte/server";
import { expect, it, vi } from "vitest";

import ProviderCredentialField from "./ProviderCredentialField.svelte";

/** Renders the field for a saved key, with or without a changed endpoint, or for a held one. */
function html(endpointChanged: boolean, held = false): string {
  return render(ProviderCredentialField, {
    props: {
      id: "openai-api-key",
      credential: { providerId: "openai", configured: true, unlocked: true, biometricProtected: true, held },
      draft: "",
      remove: false,
      endpointChanged,
      disabled: false,
      ondraftchange: vi.fn(),
      onremovechange: vi.fn(),
    },
  }).body;
}

it("asks for a key once the endpoint is no longer the one the saved key is for", () => {
  expect(html(false)).toContain('placeholder="Stored in OS credential vault"');
  expect(html(true)).toContain('placeholder="Enter API key"');
  expect(html(true)).toContain("will be removed when saved");
  expect(html(true)).toContain('for="openai-api-key"');
});

it("asks for a held key again", () => {
  expect(html(false, true)).toContain('placeholder="Enter API key"');
  expect(html(false, true)).toContain("enter the key again");
});
