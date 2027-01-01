<script lang="ts">
  import { isTauri } from "@tauri-apps/api/core";

  import { credentialStatusText } from "#lib/credential-status.ts";
  import type { ProviderCredentialStatus } from "#lib/inference.ts";

  type Props = {
    id: string;
    label?: string;
    credential: ProviderCredentialStatus;
    draft: string;
    remove: boolean;
    /** Whether saving moves the provider to another endpoint, which removes the saved key. */
    endpointChanged?: boolean;
    disabled: boolean;
    ondraftchange: (apiKey: string) => void;
    onremovechange: (remove: boolean) => void;
  };

  let {
    id,
    label = "API key",
    credential,
    draft,
    remove,
    endpointChanged = false,
    disabled,
    ondraftchange,
    onremovechange,
  }: Props = $props();
</script>

<label for={id}>{label}</label>
<div class="credential-row">
  <input
    {id}
    type="password"
    value={draft}
    placeholder={credential.configured && !credential.held && !endpointChanged
      ? "Stored in OS credential vault"
      : "Enter API key"}
    oninput={(event) => ondraftchange(event.currentTarget.value)}
    disabled={!isTauri() || disabled}
    autocomplete="new-password"
    spellcheck="false"
  />
  <button
    type="button"
    class={{ pending: remove }}
    disabled={!isTauri() || !credential.configured || disabled}
    onclick={() => onremovechange(!remove)}>{remove ? "Keep" : "Remove"}</button
  >
</div>
<p class="credential-status" aria-live="polite">
  {credentialStatusText({ credential, draft, remove, endpointChanged })}
</p>
