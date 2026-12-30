<script lang="ts">
  import { isTauri } from "@tauri-apps/api/core";

  import Icon from "#lib/Icon.svelte";
  import ProviderCredentialField from "#lib/ProviderCredentialField.svelte";
  import {
    providerErrorFromUnknown,
    validateQwenImageConfiguration,
    type ImageGenerationSetupStatus,
    type ProviderCredentialStatus,
  } from "#lib/inference.ts";

  type ValidationState = {
    status: "idle" | "testing" | "success" | "error";
    message: string;
  };

  type Props = {
    baseUrl: string;
    credential: ProviderCredentialStatus;
    credentialDraft: string;
    removeCredential: boolean;
    endpointChanged: boolean;
    disabled: boolean;
    onbaseurlchange: (baseUrl: string) => void;
    oncredentialdraftchange: (apiKey: string) => void;
    onremovecredentialchange: (remove: boolean) => void;
    ondiagnosticschange: () => Promise<void>;
  };

  let {
    baseUrl,
    credential,
    credentialDraft,
    removeCredential,
    endpointChanged,
    disabled,
    onbaseurlchange,
    oncredentialdraftchange,
    onremovecredentialchange,
    ondiagnosticschange,
  }: Props = $props();
  let validation = $state<ValidationState>({ status: "idle", message: "" });
  let capabilities = $state<ImageGenerationSetupStatus | null>(null);

  /** Clears stale capability evidence after the user changes setup. */
  function clearValidation(): void {
    validation = { status: "idle", message: "" };
    capabilities = null;
  }

  /** Validates the fixed model route without issuing a billable provider request. */
  async function validateSetup(): Promise<void> {
    validation = { status: "testing", message: "Validating setup…" };
    capabilities = null;
    try {
      const result = await validateQwenImageConfiguration(baseUrl, credentialDraft);
      onbaseurlchange(result.baseUrl);
      capabilities = result;
      validation = { status: "success", message: result.message };
    } catch (error) {
      validation = { status: "error", message: providerErrorFromUnknown(error).message };
    }
    await ondiagnosticschange();
  }
</script>

<div class="provider-setting">
  <div class="provider-setting-heading">
    <span>
      <strong>Qwen-Image-2.0</strong>
      <small>Exact unified generation and editing model</small>
    </span>
    <span class="local-badge cloud">
      <Icon name="shield" size={12} />
      Cloud
    </span>
  </div>
  <p class="credential-status"><code>qwen-image-2.0-2026-03-03</code></p>
  <ProviderCredentialField
    id="qwen-image-api-key"
    label="Model Studio API key"
    {credential}
    draft={credentialDraft}
    remove={removeCredential}
    {endpointChanged}
    {disabled}
    ondraftchange={(apiKey) => {
      oncredentialdraftchange(apiKey);
      clearValidation();
    }}
    onremovechange={(remove) => {
      onremovecredentialchange(remove);
      clearValidation();
    }}
  />
  <label for="qwen-image-endpoint">Endpoint</label>
  <div class="endpoint-row">
    <input
      id="qwen-image-endpoint"
      value={baseUrl}
      oninput={(event) => {
        onbaseurlchange(event.currentTarget.value);
        clearValidation();
      }}
      disabled={!isTauri() || disabled}
      spellcheck="false"
      autocomplete="off"
    />
    <button
      type="button"
      disabled={!isTauri() || disabled || validation.status === "testing" || (removeCredential && !credentialDraft)}
      onclick={validateSetup}>Validate setup</button
    >
  </div>
  <p class="credential-status">
    Singapore is the default region; documented Singapore and Beijing API roots are accepted. Validation checks the
    endpoint, fixed model identity, and credential shape; no image is generated or billed.
  </p>
  {#if capabilities}
    <p class="credential-status">
      Generation and editing · up to {capabilities.maxOutputs} outputs · up to
      {capabilities.maxPixels.toLocaleString()} pixels
    </p>
  {/if}
  {#if validation.message}
    <p
      class:error={validation.status === "error"}
      class:success={validation.status === "success"}
      class="test-result"
      role={validation.status === "error" ? "alert" : "status"}
    >
      {validation.message}
    </p>
  {/if}
</div>
