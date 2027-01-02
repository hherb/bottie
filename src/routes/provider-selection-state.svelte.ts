/** Provider and model selection, provider settings, and which native tools the selected model can use. */

import { isTauri } from "@tauri-apps/api/core";

import { filterUsableModels, isCloudProvider, modelKey, resolveModelSelection } from "#lib/chat.ts";
import { keyEndpointChanged } from "#lib/credential-status.ts";
import {
  discoverModels,
  providerErrorFromUnknown,
  rememberProviderSelection,
  type ModelInfo,
  type ProviderId,
  type ProviderError,
  type ProviderSettings,
} from "#lib/inference.ts";
import { DEFAULT_PROVIDER_SETTINGS, type ProviderStatus } from "#lib/presentation.ts";
import {
  emailToolsAvailable,
  emailToolsUnavailableReason,
  emailToolsBoundaryNote,
  memoryToolsAvailable,
  webToolsAvailable,
} from "./page-presentation";
import type { ToolAvailability } from "./tool-preferences";
import type { PageState } from "./page-state.svelte";

/** The parts of the page a provider change touches: the remembered tool preferences and the busy flag. */
export type ProviderSelectionHost = Pick<PageState, "tools" | "memory" | "web" | "email" | "isGenerating">;

/** Owns the selected provider and model, their discovery status, and the saved provider settings. */
export class ProviderSelectionState {
  models = $state<ModelInfo[]>([]);
  selectedProviderId = $state<ProviderId | "">("");
  selectedModelKey = $state("");
  providerStatus = $state<ProviderStatus>(isTauri() ? "checking" : "browser");
  providerError = $state<ProviderError | null>(null);
  providerSettings = $state<ProviderSettings>({ ...DEFAULT_PROVIDER_SETTINGS });

  constructor(private readonly page: ProviderSelectionHost) {}

  /** Currently selected provider-qualified model, when discovery has produced one. */
  get selectedModel(): ModelInfo | undefined {
    return this.models.find((model) => modelKey(model) === this.selectedModelKey);
  }
  /** Whether the selected route keeps prompt traffic on this device. */
  get isLocalRoute(): boolean {
    return !isCloudProvider(this.selectedProviderId);
  }
  /** Whether the selected mapped provider/model pair can accept Bottie's native memory tools. */
  get memoryAvailable(): boolean {
    return memoryToolsAvailable(this.selectedModel);
  }
  /** Whether the selected mapped provider/model can accept Bottie's native web-search tool. */
  get webAvailable(): boolean {
    return webToolsAvailable(this.selectedModel);
  }
  /** Whether configured Localmail can be used by the selected tool-capable mapped model. */
  get emailAvailable(): boolean {
    return this.page.email.configured && emailToolsAvailable(this.selectedModel);
  }
  /** Actionable path-free reason the Email control is unavailable, or empty when it is ready. */
  get emailUnavailableReason(): string {
    return emailToolsUnavailableReason(this.selectedModel, this.page.email.configured);
  }
  /** Exact provider and Localmail delivery disclosure for one enabled Email request. */
  get emailBoundaryNote(): string {
    return emailToolsBoundaryNote(this.selectedModel);
  }
  /** Current capability and connector gates for remembered native-tool preferences. */
  get toolAvailability(): ToolAvailability {
    return { memory: this.memoryAvailable, web: this.webAvailable, email: this.emailAvailable };
  }
  /** Discovers streaming text models for one provider and resolves a stable selection. */
  async refreshModels(providerId: ProviderId | "" = this.selectedProviderId): Promise<void> {
    if (!isTauri()) return;
    this.providerStatus = "checking";
    this.providerError = null;
    try {
      const usable = filterUsableModels(await discoverModels(providerId || undefined));
      const resolved = resolveModelSelection(
        usable,
        providerId,
        this.providerSettings.lastProviderId,
        this.providerSettings.lastModelId,
      );
      this.selectedProviderId = resolved.providerId;
      this.models = resolved.models;
      const currentSelectionAvailable = this.models.some((model) => modelKey(model) === this.selectedModelKey);
      if (!currentSelectionAvailable) this.selectedModelKey = resolved.selectedModelKey;
      this.page.tools.restore(this.providerSettings, this.toolAvailability);
      this.providerStatus = this.models.length > 0 ? "available" : "offline";
      if (this.models.length === 0) {
        this.providerError = {
          code: "unavailable",
          message: "The selected provider did not report a streaming text model.",
          retryable: true,
        };
      } else {
        await this.rememberCurrentSelection();
      }
    } catch (error) {
      this.models = [];
      this.selectedModelKey = "";
      this.providerStatus = "offline";
      this.providerError = providerErrorFromUnknown(error);
      this.page.tools.restore(this.providerSettings, this.toolAvailability);
    }
  }
  /** Switches provider and refreshes only that provider's model list. */
  async changeProvider(providerId: ProviderId): Promise<void> {
    this.page.memory.disable();
    this.page.web.disable();
    this.page.email.disable();
    this.selectedProviderId = providerId;
    this.models = [];
    this.selectedModelKey = "";
    await this.refreshModels(providerId);
  }
  /** Applies and persists a model selection from the toolbar. */
  async changeModel(selectedModelKey: string): Promise<void> {
    this.selectedModelKey = selectedModelKey;
    this.page.tools.restore(this.providerSettings, this.toolAvailability);
    await this.rememberCurrentSelection();
  }

  /**
   * Applies saved provider settings and rediscovers models.
   *
   * After a key change that failed (`keysSaved` is false) it does not look for the models of a cloud provider:
   * that reads the saved key, so a user who cancelled the unlock prompt would be asked again at once (#364). The
   * model list then stays as it was until models are next looked for: the next save, a provider change or Retry
   * connection. If the endpoint of that provider changed, the list is dropped instead, because saving removed the
   * key it was read with (#348). With no provider selected it still looks, because the page has no model to offer
   * otherwise.
   */
  async applyProviderSettings(settings: ProviderSettings, keysSaved: boolean): Promise<void> {
    const provider = this.selectedProviderId;
    const endpointMoved = isCloudProvider(provider) && keyEndpointChanged(this.providerSettings, settings, provider);
    this.providerSettings = settings;
    if (keysSaved || this.isLocalRoute) return this.refreshModels();
    if (!endpointMoved) return;
    this.models = [];
    this.selectedModelKey = "";
    this.providerStatus = "offline";
    this.providerError = {
      code: "unavailable",
      message:
        "This provider's endpoint changed, but not every API key change was stored. " +
        "Check its API key in Settings, then retry.",
      retryable: true,
    };
    this.page.tools.restore(this.providerSettings, this.toolAvailability);
  }

  /** Refreshes secret-free Localmail readiness and reapplies the remembered Email preference. */
  async refreshEmailTools(): Promise<void> {
    await this.page.email.refresh();
    this.page.tools.restore(this.providerSettings, this.toolAvailability);
  }

  /** Toggles and persists one native-tool preference without bypassing current readiness. */
  async toggleTool(tool: "memory" | "web" | "email"): Promise<void> {
    this.providerSettings = await this.page.tools.toggle(
      tool,
      this.providerSettings,
      this.toolAvailability,
      this.page.isGenerating,
    );
  }

  /** Records the active provider/model pair when it differs from persisted settings. */
  private async rememberCurrentSelection(): Promise<void> {
    const model = this.selectedModel;
    if (!model || !this.selectedProviderId) return;
    if (
      this.providerSettings.lastProviderId === this.selectedProviderId &&
      this.providerSettings.lastModelId === model.modelId
    ) {
      return;
    }
    try {
      this.providerSettings = await rememberProviderSelection(this.selectedProviderId, model.modelId);
    } catch (error) {
      console.warn("Could not remember the provider and model selection", error);
    }
  }
}
