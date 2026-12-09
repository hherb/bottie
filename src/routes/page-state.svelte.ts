/** Reactive presentation state and actions for the Bottie conversation shell. */

import { invoke, isTauri } from "@tauri-apps/api/core";

import { applyAttachmentProcessingUpdateToMessages } from "$lib/attachment";
import { DEFAULT_APPEARANCE, type AppearancePreferences } from "$lib/appearance";
import { buildTranscriptComposerDraft, canUseTranscriptAsText, microphoneFeedback } from "$lib/microphone";
import { voiceTurnAction, voiceTurnTranscript, type VoiceConversationStatus } from "$lib/voice-conversation";
import type { LocalImageAcquisitionStatus, LocalImageAvailabilityMetadata } from "$lib/local-image";
import {
  chatTurnsForMessages,
  completionMeta,
  draftImageDeliveryBlocker,
  filterUsableModels,
  isCloudProvider,
  modelKey,
  requestMessageForResponse,
  resolveModelSelection,
  recordedAudioUnavailableReason,
  toggleReasoningEffort,
} from "$lib/chat";
import {
  cancelImageGeneration,
  cancelChat,
  discoverModels,
  getProviderSettings,
  providerErrorFromUnknown,
  rememberProviderSelection,
  startChat,
  startImageEditing as invokeImageEditing,
  startImageGeneration as invokeImageGeneration,
  retryImageGeneration as invokeImageGenerationRetry,
  validateQwenImageConfiguration,
  type ImageEditingSourceRequest,
  type ImageGenerationEvent,
  type ModelInfo,
  type ProviderId,
  type ProviderError,
  type ProviderSettings,
  type ReasoningEffort,
  type StreamEvent,
  type Usage,
} from "$lib/inference";
import {
  imageGenerationRequestOptions,
  prepareImageEditingSources,
  prepareImageGenerationPrompt,
  type ImageGenerationExecution,
  type ImageGenerationSize,
  type ImageGenerationResolution,
} from "$lib/image-generation";
import { defaultImageResolution } from "$lib/image-options";
import { isKastellanPrompt } from "$lib/kastellan";
import {
  DEFAULT_PROVIDER_SETTINGS,
  INITIAL_MESSAGES,
  nextMessageId,
  type GeneratedAsset,
  type Message,
  type ProviderStatus,
  type RuntimeInfo,
} from "$lib/presentation";
import { ConversationState } from "./conversation-state.svelte";
import { storedMessageToPresentation } from "./conversation-presentation";
import { AttachmentState } from "./attachment-state.svelte";
import { RecoveryState } from "./recovery-state.svelte";
import {
  emailToolsAvailable,
  emailToolsUnavailableReason,
  emailToolsBoundaryNote,
  memoryToolsAvailable,
  webToolsAvailable,
} from "./page-presentation";
import { FirstRunSetupState } from "./first-run-setup-state.svelte";
import { ComposerInteractionState } from "./composer-interaction-state";
import { CommandPaletteState } from "./command-palette-state.svelte";
import { MicrophoneState } from "./microphone-state.svelte";
import { LocalImageAcquisitionState } from "./local-image-acquisition-state.svelte";
import { LocalImageWorkerImportState } from "./local-image-worker-import-state.svelte";
import { PythonApprovalState } from "./python-approval-state.svelte";
import { SpeechState } from "./speech-state.svelte";
import { VoiceConversationState } from "./voice-conversation-state.svelte";
import { KastellanState } from "./kastellan-state.svelte";
import { ToolPreferenceState, type ToolAvailability } from "./tool-preferences";

const IDLE_STAGE = -1;
const STARTING_STAGE = 0;
const STREAMING_STAGE = 1;
/** Owns the reactive state and imperative actions shared by the page's presentation components. */
export class PageState {
  /** Local WebView presentation preference, kept outside native provider settings. */
  appearance = $state<AppearancePreferences>({ ...DEFAULT_APPEARANCE });
  messages = $state<Message[]>(isTauri() ? [] : INITIAL_MESSAGES.map((message) => ({ ...message })));
  private chatPrompt = $state("");
  private imagePrompt = $state("");
  /** Keeps each tab's draft independent while the conversation timeline remains shared. */
  get prompt(): string {
    return this.imageMode ? this.imagePrompt : this.chatPrompt;
  }
  /** Writes only the active tab's draft. */
  set prompt(value: string) {
    if (this.imageMode) this.imagePrompt = value;
    else this.chatPrompt = value;
  }
  isGenerating = $state(false);
  isPersistingMessage = $state(false);
  activeStage = $state(IDLE_STAGE);
  activeRunId = $state<string | null>(null);
  activeAssistantId = $state<number | null>(null);
  showContext = $state(true);
  showSidebar = $state(false);
  showSettings = $state(false);
  runtime = $state<RuntimeInfo>({ name: "bottie", version: "preview", storage: "local" });
  models = $state<ModelInfo[]>([]);
  selectedProviderId = $state<ProviderId | "">("");
  selectedModelKey = $state("");
  providerStatus = $state<ProviderStatus>(isTauri() ? "checking" : "browser");
  providerError = $state<ProviderError | null>(null);
  currentUsage = $state<Usage | null>(null);
  reasoningEffort = $state<ReasoningEffort>("off");
  imageMode = $state(false);
  imageExecution = $state<ImageGenerationExecution>("cloud");
  imageSize = $state<ImageGenerationSize>("square");
  imageResolution = $state<ImageGenerationResolution | null>(null);
  /** Uses the route's default until the user deliberately chooses a resolution. */
  get selectedImageResolution(): ImageGenerationResolution {
    return this.imageResolution ?? defaultImageResolution(this.imageExecution);
  }
  imageCount = $state(1);
  imageFeedback = $state("");
  selectedGeneratedImageSourceIds = $state<string[]>([]);
  localImageAvailability = $state<LocalImageAvailabilityMetadata | null>(null);
  localImageAvailabilityFailed = $state(!isTauri());
  microphoneTranscriptDraftFeedback = $state("");
  microphoneTranscriptDraftError = $state(false);
  tools = new ToolPreferenceState();
  memory = this.tools.memory;
  web = this.tools.web;
  email = this.tools.email;
  providerSettings = $state<ProviderSettings>({ ...DEFAULT_PROVIDER_SETTINGS });
  recovery = new RecoveryState();
  history = new ConversationState();
  attachment = new AttachmentState();
  firstRun = new FirstRunSetupState();
  interaction = new ComposerInteractionState();
  commandPalette = new CommandPaletteState();
  microphone = new MicrophoneState();
  localImageAcquisition = new LocalImageAcquisitionState();
  localImageWorkerImport = new LocalImageWorkerImportState();
  pythonApproval = new PythonApprovalState();
  speech = new SpeechState();
  /** Hands-free conversation session; its status changes drive one turn decision at a time. */
  voice = new VoiceConversationState((status) => void this.reconcileVoiceTurn(status));
  /** Bounded orchestration guidance for a voice turn the page could not submit. */
  voiceFeedback = $state("");
  /** `@kastellan:` requests, answered in the background into this page's timeline. */
  kastellan = new KastellanState({
    messages: () => this.messages,
    replaceMessages: (messages) => (this.messages = messages),
    activeConversationId: () => this.history.activeConversationId,
    isBusy: () => this.isGenerating || this.isPersistingMessage,
    reload: () => this.history.refreshAfterGeneration(),
    scrollToBottom: (behavior) => this.interaction.scrollToBottom(behavior),
  });

  private generationRun = 0;
  private cancellationRequested = false;
  private activeGenerationKind: "chat" | "image" | null = null;
  private activeImageExecution: ImageGenerationExecution = "cloud";
  private activeImageEditing = false;
  /** Set once the current conversation turn's transcript entered the ordinary send path. */
  private voiceTurnSubmitted = false;
  /** Keeps one reconciliation from re-entering itself through its own status observer. */
  private voiceReconciling = false;
  /** Set after a recovery resume so a stale capture status cannot request the same resume repeatedly. */
  private voiceResumeRequested = false;
  /** Currently selected provider-qualified model, when discovery has produced one. */
  get selectedModel(): ModelInfo | undefined {
    return this.models.find((model) => modelKey(model) === this.selectedModelKey);
  }
  /** Whether the current provider and model selection can accept a message. */
  get canSend(): boolean {
    return this.providerStatus === "available" && Boolean(this.selectedModel) && !this.isPersistingMessage;
  }
  /** Whether the current local draft can remain editable independently from provider send readiness. */
  get canCompose(): boolean {
    return (
      !this.isPersistingMessage &&
      (this.imageMode || this.canSend || this.prompt.length > 0 || canUseTranscriptAsText(this.microphone.status))
    );
  }
  /** Whether app-shell shortcuts must stay off: a blocking screen or modal is up, or storage is not ready (#288). */
  get shortcutsBlocked(): boolean {
    return (
      !this.recovery.isReady ||
      this.commandPalette.open ||
      this.showSettings ||
      Boolean(this.pythonApproval.approval) ||
      this.firstRun.requiresSetup(this.providerSettings)
    );
  }
  /** Whether the explicit selected image route and any ordered draft sources are ready. */
  get canGenerateImage(): boolean {
    return (
      isTauri() &&
      !this.isGenerating &&
      !this.isPersistingMessage &&
      !this.microphone.isActive &&
      prepareImageEditingSources(this.imageExecution, this.attachment.items, this.selectedGeneratedImageSources).ok &&
      (this.imageExecution === "cloud" || this.localImageAvailability?.availability === "ready")
    );
  }
  /** Path-free draft guidance for text-to-image generation or ordered reference-image editing. */
  get imageAttachmentNote(): string {
    const prepared = prepareImageEditingSources(
      this.imageExecution,
      this.attachment.items,
      this.selectedGeneratedImageSources,
    );
    if (!prepared.ok) return prepared.message;
    if (prepared.sources.length === 0) return "Image generation is explicit and separate from ordinary chat send.";
    return `${prepared.sources.length} ready reference image${prepared.sources.length === 1 ? "" : "s"} will be sent in visible order.`;
  }
  /** Completed current-lineage assets retained in the user's explicit selection order. */
  get selectedGeneratedImageSources(): GeneratedAsset[] {
    const completed = new Map<string, GeneratedAsset>();
    for (const message of this.messages) {
      for (const asset of message.generatedAssets ?? []) {
        if (asset.status === "completed") completed.set(asset.id, asset);
      }
    }
    return this.selectedGeneratedImageSourceIds.flatMap((id) => {
      const asset = completed.get(id);
      return asset ? [asset] : [];
    });
  }
  /** Whether one more completed generated source can join the bounded Cloud draft. */
  get canSelectGeneratedImageSource(): boolean {
    return (
      this.imageMode &&
      this.imageExecution === "cloud" &&
      !this.isGenerating &&
      !this.isPersistingMessage &&
      this.attachment.items.length + this.selectedGeneratedImageSources.length < 3
    );
  }

  /** Adds or removes one visible completed generated image from the current Cloud edit draft. */
  toggleGeneratedImageSource(assetId: string): void {
    if (this.isGenerating || this.isPersistingMessage) return;
    if (this.selectedGeneratedImageSourceIds.includes(assetId)) {
      this.selectedGeneratedImageSourceIds = this.selectedGeneratedImageSourceIds.filter((id) => id !== assetId);
      return;
    }
    if (!this.canSelectGeneratedImageSource) return;
    const candidate = this.messages
      .flatMap((message) => message.generatedAssets ?? [])
      .find((asset) => asset.id === assetId && asset.status === "completed");
    if (!candidate) return;
    const prepared = prepareImageEditingSources(this.imageExecution, this.attachment.items, [
      ...this.selectedGeneratedImageSources,
      candidate,
    ]);
    if (!prepared.ok) {
      this.imageFeedback = prepared.message;
      return;
    }
    this.selectedGeneratedImageSourceIds = [...this.selectedGeneratedImageSourceIds, assetId];
  }

  /** Toggles the explicit image composer and drops ephemeral generated-source choices when leaving it. */
  toggleImageMode(): void {
    if (this.isGenerating || this.isPersistingMessage || this.microphone.isActive) return;
    this.imageMode = !this.imageMode;
    if (!this.imageMode) this.selectedGeneratedImageSourceIds = [];
    this.interaction.resizeComposer();
  }

  /** Selects one explicit image backend and removes Cloud-only generated references from Local 2512. */
  setImageExecution(execution: ImageGenerationExecution): void {
    this.imageExecution = execution;
    if (execution === "local") this.selectedGeneratedImageSourceIds = [];
  }
  /** Whether every current image has a ready derivative and an explicitly vision-capable route. */
  get attachmentsCanSubmit(): boolean {
    return this.attachment.canSubmit(this.selectedModel, this.history.conversationAttachments);
  }
  /** Whether an explicitly selected stopped recording can use the current provider route. */
  get audioCanSubmit(): boolean {
    return !this.microphone.sendAudio || this.audioUnavailableReason === null;
  }
  /** Path-free capability explanation for the current stopped recording. */
  get audioUnavailableReason(): string | null {
    return recordedAudioUnavailableReason(this.selectedModel);
  }
  /** Whether branch-independent conversation images can be applied to a regenerated request. */
  get conversationAttachmentsCanSubmit(): boolean {
    return draftImageDeliveryBlocker(this.history.conversationAttachments, this.selectedModel) === null;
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
    return this.email.configured && emailToolsAvailable(this.selectedModel);
  }
  /** Actionable path-free reason the Email control is unavailable, or empty when it is ready. */
  get emailUnavailableReason(): string {
    return emailToolsUnavailableReason(this.selectedModel, this.email.configured);
  }
  /** Exact provider and Localmail delivery disclosure for one enabled Email request. */
  get emailBoundaryNote(): string {
    return emailToolsBoundaryNote(this.selectedModel);
  }
  /** Current capability and connector gates for remembered native-tool preferences. */
  private get toolAvailability(): ToolAvailability {
    return { memory: this.memoryAvailable, web: this.webAvailable, email: this.emailAvailable };
  }
  /** Loads native runtime information, persisted settings, and available models. */
  async initialize(): Promise<void> {
    if (!isTauri()) {
      this.providerError = {
        code: "unavailable",
        message: "Browser preview is disconnected. Open the native Tauri app to use inference providers.",
        retryable: false,
      };
      return;
    }
    await this.attachment.listenForProcessingUpdates((update) => {
      this.messages = applyAttachmentProcessingUpdateToMessages(this.messages, update);
      this.history.applyAttachmentProcessingUpdate(update);
    });
    await this.kastellan.listen();
    try {
      this.runtime = await invoke<RuntimeInfo>("app_info");
    } catch (error) {
      console.warn("Could not read the native runtime information", error);
    }
    try {
      this.providerSettings = await getProviderSettings();
      this.selectedProviderId = this.providerSettings.lastProviderId ?? "";
    } catch (error) {
      console.warn("Could not read provider settings", error);
    }
    void this.localImageAcquisition.initialize((status) => this.applyLocalImageAcquisitionStatus(status));
    if (!(await this.recovery.initialize())) {
      this.providerStatus = "offline";
      return;
    }
    const [messages] = await Promise.all([
      this.history.initialize(),
      this.refreshModels(),
      this.email.refresh(),
      this.microphone.initialize(),
      this.pythonApproval.initialize(),
      this.speech.initialize(),
    ]);
    this.messages = messages;
    this.tools.restore(this.providerSettings, this.toolAvailability);
  }
  /** Reuses readiness captured by the acquisition coordinator's one serialized native inspection. */
  private applyLocalImageAcquisitionStatus(status: LocalImageAcquisitionStatus): void {
    this.localImageAvailabilityFailed = false;
    this.localImageAvailability = {
      modelId: status.modelId,
      packageId: status.packageId,
      runtimeId: status.runtimeId,
      license: status.license,
      sourceRevision: status.sourceRevision,
      expectedDiskBytes: status.expectedDiskBytes,
      workerExpectedDiskBytes: status.workerExpectedDiskBytes,
      requiredMemoryBytes: status.requiredMemoryBytes,
      availability: status.availability,
    };
  }
  /** Opens the native picker and imports only the exact worker currently disclosed by Rust. */
  async importLocalImageWorker(): Promise<void> {
    const metadata = this.localImageAvailability;
    if (!metadata || this.isGenerating) return;
    await this.localImageWorkerImport.start(
      metadata,
      (availability) => (this.localImageAvailability = availability),
      () => this.localImageAcquisition.refresh(),
    );
  }
  /** Releases native event listeners when the page is unmounted. */
  dispose(): void {
    this.attachment.dispose();
    this.microphone.dispose();
    this.localImageAcquisition.dispose();
    this.pythonApproval.dispose();
    this.speech.dispose();
    this.voice.dispose();
    this.kastellan.dispose();
  }
  /** Opens one persisted conversation from the sidebar. */
  async openConversation(conversationId: string): Promise<void> {
    if (this.isGenerating) return;
    if (this.speech.status.phase === "speaking") await this.speech.stop();
    const messages = await this.history.open(conversationId);
    if (messages) {
      this.messages = messages;
      this.showSidebar = false;
      await this.interaction.scrollToBottom("auto");
    }
  }
  /** Opens the preserved branch selected from native conversation-search results. */
  async openSearchResult(result: import("$lib/storage").ConversationSearchResult): Promise<void> {
    if (this.isGenerating) return;
    if (this.speech.status.phase === "speaking") await this.speech.stop();
    const messages = await this.history.openSearchResult(result);
    if (messages) {
      this.messages = messages;
      this.showSidebar = false;
      await this.interaction.scrollToBottom("auto");
    }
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
      this.tools.restore(this.providerSettings, this.toolAvailability);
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
      this.tools.restore(this.providerSettings, this.toolAvailability);
    }
  }
  /** Switches provider and refreshes only that provider's model list. */
  async changeProvider(providerId: ProviderId): Promise<void> {
    this.memory.disable();
    this.web.disable();
    this.email.disable();
    this.selectedProviderId = providerId;
    this.models = [];
    this.selectedModelKey = "";
    await this.refreshModels(providerId);
  }
  /** Applies and persists a model selection from the toolbar. */
  async changeModel(selectedModelKey: string): Promise<void> {
    this.selectedModelKey = selectedModelKey;
    this.tools.restore(this.providerSettings, this.toolAvailability);
    await this.rememberCurrentSelection();
  }

  /** Applies saved provider settings and rediscovers models. */
  async applyProviderSettings(settings: ProviderSettings): Promise<void> {
    this.providerSettings = settings;
    await this.refreshModels();
  }

  /** Refreshes secret-free Localmail readiness and reapplies the remembered Email preference. */
  async refreshEmailTools(): Promise<void> {
    await this.email.refresh();
    this.tools.restore(this.providerSettings, this.toolAvailability);
  }

  /** Toggles and persists one native-tool preference without bypassing current readiness. */
  async toggleTool(tool: "memory" | "web" | "email"): Promise<void> {
    this.providerSettings = await this.tools.toggle(
      tool,
      this.providerSettings,
      this.toolAvailability,
      this.isGenerating,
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

  /**
   * Starts one provider-qualified chat stream and normalizes its events into message state.
   *
   * Returns whether the draft was persisted and handed to the response path, so a caller that supplied the
   * prompt itself (voice mode) can recover when submission never began.
   */
  async sendMessage(): Promise<boolean> {
    const submittedPrompt = this.prompt.trim();
    if (
      !submittedPrompt ||
      this.isGenerating ||
      !this.canRespondTo(submittedPrompt) ||
      !this.attachmentsCanSubmit ||
      !this.audioCanSubmit
    ) {
      return false;
    }
    this.isPersistingMessage = true;
    if (this.speech.status.phase === "speaking") await this.speech.stop();
    const submittedAttachments = this.attachment.beginSubmission();
    const runContext = await this.history.persistUserMessage(
      submittedPrompt,
      submittedAttachments.map((attachment) => attachment.id),
    );
    this.isPersistingMessage = false;
    if (!runContext) {
      this.attachment.cancelSubmission();
      return false;
    }
    const completedAttachments = this.attachment.finishSubmission();
    this.messages.push({
      id: nextMessageId(),
      storageId: runContext.requestMessageId,
      role: "user",
      content: submittedPrompt,
      attachments: completedAttachments,
    });
    this.prompt = "";
    this.attachment.clear();
    this.interaction.resizeComposer();
    await this.startResponse(runContext, submittedPrompt);
    return true;
  }

  /** Whether a request can be answered now: Kastellan needs no selected model or reachable provider. */
  private canRespondTo(prompt: string): boolean {
    return isKastellanPrompt(prompt) ? !this.isPersistingMessage : this.canSend;
  }

  /** Routes one persisted request to Kastellan or to the selected model. */
  private async startResponse(runContext: import("$lib/storage").ProviderRunContext, prompt: string): Promise<void> {
    if (isKastellanPrompt(prompt)) await this.kastellan.dispatch(runContext, prompt);
    else await this.startGeneration(runContext);
  }

  /** Persists one explicit image prompt, then starts the disclosed selected image route. */
  async generateImage(): Promise<void> {
    if (!this.imageMode || !this.canGenerateImage) return;
    const execution = this.imageExecution;
    const localModelId = execution === "local" ? this.localImageAvailability?.modelId : undefined;
    const options = imageGenerationRequestOptions(
      execution,
      this.imageSize,
      this.imageCount,
      this.selectedImageResolution,
      localModelId,
    );
    const preparedSources = prepareImageEditingSources(
      execution,
      this.attachment.items,
      this.selectedGeneratedImageSources,
    );
    if (!preparedSources.ok) {
      this.imageFeedback = preparedSources.message;
      return;
    }
    const preparedPrompt = prepareImageGenerationPrompt(this.prompt, localModelId);
    if (!preparedPrompt.ok) {
      this.providerError = {
        code: "invalid_request",
        message: preparedPrompt.message,
        retryable: false,
      };
      this.imageFeedback = preparedPrompt.message;
      return;
    }
    const submittedPrompt = preparedPrompt.prompt;
    this.isPersistingMessage = true;
    this.attachment.beginSubmission();
    if (execution === "cloud") {
      this.imageFeedback = "Checking the saved cloud image setup…";
      try {
        await validateQwenImageConfiguration(this.providerSettings.qwenImageBaseUrl);
      } catch (error) {
        const normalized = providerErrorFromUnknown(error);
        this.providerError = normalized;
        this.imageFeedback = normalized.message;
        this.attachment.cancelSubmission();
        this.isPersistingMessage = false;
        return;
      }
    }
    this.imageFeedback = "Saving the image prompt locally…";
    if (this.speech.status.phase === "speaking") await this.speech.stop();
    const attachmentIds = preparedSources.sources.flatMap((source) =>
      source.sourceType === "attachment" ? [source.sourceId] : [],
    );
    const runContext = await this.history.persistUserMessage(submittedPrompt, attachmentIds);
    this.isPersistingMessage = false;
    if (!runContext) {
      this.attachment.cancelSubmission();
      this.imageFeedback = "The image prompt could not be saved.";
      return;
    }
    const completedAttachments = this.attachment.finishSubmission();
    this.messages.push({
      id: nextMessageId(),
      storageId: runContext.requestMessageId,
      role: "user",
      content: submittedPrompt,
      attachments: completedAttachments,
    });
    const accepted = await this.startImageGeneration(
      runContext,
      submittedPrompt,
      execution,
      preparedSources.sources,
      localModelId,
      options,
    );
    if (!accepted) return;
    this.prompt = "";
    this.attachment.clear();
    this.selectedGeneratedImageSourceIds = [];
    this.interaction.resizeComposer();
  }

  /** Starts one native image run and reports whether the native boundary accepted it. */
  private async startImageGeneration(
    runContext: import("$lib/storage").ProviderRunContext,
    prompt: string,
    execution: ImageGenerationExecution,
    sources: ImageEditingSourceRequest[],
    localModelId: string | undefined,
    options: ReturnType<typeof imageGenerationRequestOptions>,
  ): Promise<boolean> {
    this.isGenerating = true;
    this.activeGenerationKind = "image";
    this.cancellationRequested = false;
    this.activeRunId = null;
    this.providerError = null;
    this.activeImageExecution = execution;
    this.activeImageEditing = sources.length > 0;
    this.imageFeedback = this.activeImageEditing
      ? "Starting the disclosed hosted image edit…"
      : this.activeImageExecution === "local"
        ? "Starting the disclosed local generation…"
        : "Starting the disclosed cloud generation…";
    const run = ++this.generationRun;
    let nativeAccepted = false;
    try {
      const request = {
        conversationId: runContext.conversationId,
        requestMessageId: runContext.requestMessageId,
        prompt,
        ...options,
      };
      const onEvent = (event: ImageGenerationEvent) => this.handleImageGenerationEvent(event, run);
      const accepted = this.activeImageEditing
        ? await invokeImageEditing({ ...request, sources }, onEvent)
        : await invokeImageGeneration(
            { ...request, execution: this.activeImageExecution, ...(localModelId ? { localModelId } : {}) },
            onEvent,
          );
      nativeAccepted = true;
      if (run !== this.generationRun) {
        await cancelImageGeneration(accepted.runId);
        return false;
      }
      if (this.activeRunId === null) this.activeRunId = accepted.runId;
      if (!this.messages.some((message) => message.storageId === accepted.message.id)) {
        this.applyGeneratedMessage(accepted.message);
      }
      if (this.cancellationRequested) await cancelImageGeneration(accepted.runId);
      return true;
    } catch (error) {
      if (run !== this.generationRun) return false;
      const normalized = providerErrorFromUnknown(error);
      this.providerError = normalized;
      this.imageFeedback = normalized.message;
      this.finishGeneration(run);
      return nativeAccepted;
    }
  }

  /** Applies path-free progress and already-durable terminal image messages. */
  private handleImageGenerationEvent(event: ImageGenerationEvent, run: number): void {
    if (run !== this.generationRun) return;
    this.activeRunId = event.runId;
    if (event.type === "started") {
      this.applyGeneratedMessage(event.message);
      this.imageFeedback = this.activeImageEditing
        ? "Editing with the exact hosted Qwen-Image-2.0 checkpoint…"
        : this.activeImageExecution === "local"
          ? "Generating with the disclosed local image model…"
          : "Generating with the exact hosted Qwen-Image-2.0 checkpoint…";
    } else if (event.type === "progress") {
      const outputLabel = `${event.total} image${event.total === 1 ? "" : "s"}`;
      if (event.stage === "generating") {
        this.imageFeedback = `Generating ${event.total} ${this.activeImageExecution} image${event.total === 1 ? "" : "s"}…`;
      } else {
        this.imageFeedback =
          this.activeImageExecution === "local"
            ? `Validating ${outputLabel} from the local image runtime…`
            : `Downloading and validating ${outputLabel}…`;
      }
    } else if (event.type === "completed") {
      this.applyGeneratedMessage(event.message);
      this.imageFeedback = "Generated PNG bytes are stored privately on this device.";
      void this.finalizeNativeGeneration(run);
    } else if (event.type === "cancelled") {
      this.applyGeneratedMessage(event.message);
      this.imageFeedback = "Image generation cancelled; temporary bytes were discarded.";
      void this.finalizeNativeGeneration(run);
    } else {
      if (event.message) this.applyGeneratedMessage(event.message);
      this.providerError = event.error;
      this.imageFeedback = event.error.message;
      void this.finalizeNativeGeneration(run);
    }
  }

  /** Retries one selected failed or cancelled image response from its native durable request. */
  async retryGeneratedImage(responseId: number): Promise<void> {
    if (this.isGenerating) return;
    const response = this.messages.find(
      (message) =>
        message.id === responseId &&
        message.role === "assistant" &&
        message.storageId &&
        message.generatedAssets?.length &&
        message.generatedAssets.every((asset) => asset.status === "failed" || asset.status === "cancelled"),
    );
    if (!response?.storageId) return;
    this.isGenerating = true;
    this.activeGenerationKind = "image";
    this.cancellationRequested = false;
    this.activeRunId = null;
    this.providerError = null;
    this.activeImageExecution = response.generatedAssets?.[0]?.execution ?? "cloud";
    this.activeImageEditing = Boolean(response.generatedAssets?.some((asset) => asset.sources.length > 0));
    this.imageFeedback = this.activeImageEditing
      ? "Retrying the saved image edit…"
      : "Retrying the saved image request…";
    const run = ++this.generationRun;
    try {
      const accepted = await invokeImageGenerationRetry({ messageId: response.storageId }, (event) =>
        this.handleImageGenerationEvent(event, run),
      );
      if (run !== this.generationRun) {
        await cancelImageGeneration(accepted.runId);
        return;
      }
      if (this.activeRunId === null) this.activeRunId = accepted.runId;
      if (!this.messages.some((message) => message.storageId === accepted.message.id)) {
        this.applyGeneratedMessage(accepted.message);
      }
      if (this.cancellationRequested) await cancelImageGeneration(accepted.runId);
    } catch (error) {
      if (run !== this.generationRun) return;
      const normalized = providerErrorFromUnknown(error);
      this.providerError = normalized;
      this.imageFeedback = normalized.message;
      this.finishGeneration(run);
    }
  }

  /** Opens one completed generated image through the native default viewer. */
  async openGeneratedImage(assetId: string): Promise<void> {
    const outcome = await this.history.openGeneratedImage(assetId);
    this.imageFeedback =
      outcome?.status === "opened" ? "Opened generated image." : (this.history.storageError?.message ?? "");
  }

  /** Exports one completed generated image without receiving its destination path. */
  async exportGeneratedImage(assetId: string): Promise<void> {
    const outcome = await this.history.exportGeneratedImage(assetId);
    if (outcome?.status === "saved") {
      this.imageFeedback = `Exported ${outcome.fileName ?? "generated image"}.`;
    } else if (this.history.storageError) {
      this.imageFeedback = this.history.storageError.message;
    }
  }

  /** Applies one native-confirmed generated-image deletion to the visible selected lineage. */
  async deleteGeneratedImage(assetId: string): Promise<void> {
    if (this.isGenerating) return;
    const messages = await this.history.deleteGeneratedImage(assetId);
    if (messages) {
      this.messages = messages;
      this.imageFeedback = "Deleted generated image.";
    } else if (this.history.storageError) {
      this.imageFeedback = this.history.storageError.message;
    }
  }

  /** Inserts or replaces one assistant image message by its opaque durable identity. */
  private applyGeneratedMessage(stored: import("$lib/storage").StoredMessage): void {
    const message = storedMessageToPresentation(stored);
    const index = this.messages.findIndex((candidate) => candidate.storageId === stored.id);
    if (index === -1) this.messages.push(message);
    else this.messages[index] = { ...message, id: this.messages[index].id };
    void this.interaction.scrollToBottom("auto");
  }

  /** Removes one durable selected-lineage association while preserving retained bytes. */
  async removeMessageAttachment(messageId: string, attachmentId: string): Promise<void> {
    if (this.isGenerating || this.isPersistingMessage) return;
    await this.history.removeMessageAttachment(this.messages, messageId, attachmentId);
  }

  /** Promotes one retained draft item into branch-independent conversation context. */
  async keepDraftAttachmentInConversation(attachmentId: string): Promise<void> {
    if (this.isGenerating || this.isPersistingMessage) return;
    const added = await this.history.addAttachmentsToConversation([attachmentId]);
    if (added) this.attachment.remove(attachmentId);
  }

  /** Removes one branch-independent association while preserving retained content. */
  async removeConversationAttachment(attachmentId: string): Promise<void> {
    if (this.isGenerating || this.isPersistingMessage) return;
    await this.history.removeAttachmentFromConversation(attachmentId);
  }

  /** Forks one durable user request and generates a response on the new selected branch. */
  async editAndRegenerate(message: Message, text: string): Promise<void> {
    if (!message.storageId || this.isGenerating || !this.canRespondTo(text) || !this.conversationAttachmentsCanSubmit) {
      return;
    }
    if (this.speech.status.phase === "speaking") await this.speech.stop();
    const branched = await this.history.branchFromUserMessage(message.storageId, text);
    if (!branched) return;
    this.messages = branched.messages;
    await this.startResponse(branched.context, text.trim());
  }

  /** Regenerates one response, optionally requiring a retryable terminal state. */
  async regenerateResponse(responseId: number, retryOnly = false): Promise<void> {
    const response = this.messages.find((message) => message.id === responseId && message.role === "assistant");
    if (retryOnly && !response?.retryable) return;
    const request = requestMessageForResponse(this.messages, responseId);
    if (request) await this.editAndRegenerate(request, request.content);
  }

  /** Starts provider generation from one already-persisted request on the selected branch. */
  private async startGeneration(runContext: import("$lib/storage").ProviderRunContext): Promise<void> {
    this.isGenerating = true;
    this.activeGenerationKind = "chat";
    const run = ++this.generationRun;
    this.activeStage = STARTING_STAGE;
    this.activeRunId = null;
    this.cancellationRequested = false;
    this.currentUsage = null;
    this.providerError = null;
    const model = this.selectedModel;
    const requestMessages = chatTurnsForMessages(this.messages);
    const assistantId = nextMessageId();
    this.activeAssistantId = assistantId;
    this.messages.push({
      id: assistantId,
      role: "assistant",
      content: "",
      model: model ? `${model.displayName} · ${model.providerName}` : "Selected model",
      retryable: false,
    });
    const startedAt = performance.now();
    await this.interaction.scrollToBottom();

    try {
      const chatRun = await startChat(
        {
          providerId: model!.providerId,
          modelId: model!.modelId,
          messages: requestMessages,
          memoryEnabled: this.memory.enabled,
          webEnabled: this.web.enabled,
          emailEnabled: this.email.enabled,
          audioEnabled: this.microphone.sendAudio,
          retainAudio: this.microphone.retainAudio,
          settings: { reasoningEffort: this.reasoningEffort },
        },
        runContext,
        (event) => this.handleStreamEvent(event, run, assistantId, startedAt),
      );
      if (run === this.generationRun) {
        this.activeRunId = chatRun.runId;
        await this.microphone.refreshAfterSubmission();
        if (this.cancellationRequested) await cancelChat(chatRun.runId);
      } else await cancelChat(chatRun.runId);
    } catch (error) {
      if (run !== this.generationRun) return;
      const normalized = providerErrorFromUnknown(error);
      const reply = this.messages.find((message) => message.id === assistantId);
      if (reply) {
        reply.content = normalized.message;
        reply.error = true;
        reply.retryable = normalized.retryable;
      }
      this.providerError = normalized;
      if (normalized.code === "unavailable") this.providerStatus = "offline";
      await this.finalizeNativeGeneration(run);
    }
  }

  /** Selects one preserved branch when generation is idle. */
  async selectConversationBranch(branchId: string): Promise<void> {
    if (this.isGenerating || this.isPersistingMessage || branchId === this.history.currentBranchId) return;
    if (this.speech.status.phase === "speaking") await this.speech.stop();
    const messages = await this.history.selectBranch(branchId);
    if (messages) {
      this.messages = messages;
      await this.interaction.scrollToBottom("auto");
    }
  }

  /** Applies one normalized provider event to the active assistant response. */
  private handleStreamEvent(event: StreamEvent, run: number, assistantId: number, startedAt: number): void {
    if (run !== this.generationRun) return;
    this.activeRunId = event.runId;
    const reply = this.messages.find((message) => message.id === assistantId);
    if (!reply) return;
    if (event.type === "started") {
      this.activeStage = STREAMING_STAGE;
    } else if (event.type === "text_delta") {
      reply.content += event.delta;
      void this.interaction.scrollToBottom("auto");
    } else if (event.type === "reasoning_delta") {
      reply.reasoning = (reply.reasoning ?? "") + event.delta;
      void this.interaction.scrollToBottom("auto");
    } else if (event.type === "usage_updated") {
      this.currentUsage = event.usage;
    } else if (event.type === "completed") {
      this.currentUsage = event.usage ?? this.currentUsage;
      reply.meta = completionMeta(startedAt, performance.now(), this.currentUsage);
      reply.retryable = false;
      void this.finalizeNativeGeneration(run);
    } else if (event.type === "cancelled") {
      if (reply.content === "") reply.content = "Generation stopped.";
      reply.meta = "Stopped · partial response";
      reply.retryable = true;
      void this.finalizeNativeGeneration(run);
    } else if (event.type === "failed") {
      reply.error = true;
      reply.retryable = event.error.retryable;
      reply.content = reply.content
        ? `${reply.content}\n\nGeneration stopped: ${event.error.message}`
        : event.error.message;
      this.providerError = event.error;
      if (event.error.code === "unavailable") this.providerStatus = "offline";
      void this.finalizeNativeGeneration(run);
    }
  }

  /** Refreshes navigation after Rust has durably closed the response and provider run. */
  private async finalizeNativeGeneration(run: number): Promise<void> {
    this.isPersistingMessage = true;
    const messages = await this.history.refreshAfterGeneration();
    if (messages) this.messages = messages;
    this.isPersistingMessage = false;
    this.finishGeneration(run);
  }

  /** Toggles the next request between no reasoning and low reasoning. */
  toggleReasoning(): void {
    if (!this.isGenerating) this.reasoningEffort = toggleReasoningEffort(this.reasoningEffort);
  }

  /** Clears transient state when the active generation ends. */
  private finishGeneration(run: number): void {
    if (run !== this.generationRun) return;
    this.isGenerating = false;
    this.activeStage = IDLE_STAGE;
    this.activeRunId = null;
    this.activeAssistantId = null;
    this.cancellationRequested = false;
    this.activeGenerationKind = null;
  }

  /** Requests cancellation while native orchestration retains the latest durable checkpoint. */
  stopGenerating(): void {
    if (this.cancellationRequested) return;
    this.cancellationRequested = true;
    const runId = this.activeRunId;
    const reply = this.messages.find((message) => message.id === this.activeAssistantId);
    if (reply) reply.meta = "Stopping · saving partial response";
    if (runId) {
      if (this.activeGenerationKind === "image") void cancelImageGeneration(runId);
      else void cancelChat(runId);
    }
  }
  /** Interrupts active Bottie output before starting one explicit local voice capture. */
  async startMicrophoneCapture(): Promise<void> {
    // One conversation session owns native input; push-to-talk resumes after it ends.
    if (this.microphone.isActive || this.voice.status.active) return;
    this.clearMicrophoneTranscriptDraftFeedback();
    if (this.isGenerating) this.stopGenerating();
    if (this.speech.status.phase === "speaking" && !(await this.speech.stop())) return;
    await this.microphone.start();
  }
  /** Starts one explicit hands-free conversation over the selected microphone. */
  async startVoiceConversation(): Promise<void> {
    if (this.microphone.isActive) return;
    this.clearMicrophoneTranscriptDraftFeedback();
    this.voiceFeedback = "";
    this.voiceTurnSubmitted = false;
    this.voiceResumeRequested = false;
    await this.voice.start();
    await this.microphone.refresh();
  }
  /** Ends the hands-free conversation and releases native capture. */
  async endVoiceConversation(): Promise<void> {
    this.voiceFeedback = "";
    this.voiceTurnSubmitted = false;
    this.voiceResumeRequested = false;
    await this.voice.end();
  }
  /** Interrupts the spoken reply and its generation, then reopens listening for the next turn. */
  async interruptVoiceTurn(): Promise<void> {
    this.voiceFeedback = "";
    this.voiceTurnSubmitted = false;
    this.voiceResumeRequested = false;
    await this.voice.interrupt();
  }
  /**
   * Takes at most one conversation turn decision from the latest native status.
   *
   * The native smoke path is fixed: arm the next reply, submit it through the ordinary send path, and reopen
   * listening only after that reply drained or the turn lost its reply before dispatch.
   */
  private async reconcileVoiceTurn(status: VoiceConversationStatus): Promise<void> {
    if (!status.active) {
      this.voiceTurnSubmitted = false;
      this.voiceResumeRequested = false;
      return;
    }
    // A new capture belongs to a new turn, so the previous turn's markers must not suppress or repeat it.
    if (this.microphone.isActive) {
      this.voiceTurnSubmitted = false;
      this.voiceResumeRequested = false;
    }
    // Acquire the re-entrancy guard before any await: two observer calls must never both decide to submit.
    if (this.voiceReconciling) return;
    this.voiceReconciling = true;
    try {
      // Conversation capture opens and closes natively, so the composer's own polling may be idle by now; read the
      // native status before deciding, including the final transcript that arrives after capture stops.
      await this.microphone.refresh();
      const action = voiceTurnAction({
        active: status.active,
        phase: status.phase,
        pendingReply: status.pendingReply,
        speechProgress: status.speechProgress,
        busy: this.isGenerating || this.isPersistingMessage,
        capturing: this.microphone.isActive,
        microphone: this.microphone.status,
        turnSubmitted: this.voiceTurnSubmitted,
        resumeRequested: this.voiceResumeRequested,
      });
      if (action === "resume") await this.resumeVoiceListening();
      else if (action === "submit") await this.submitVoiceTurn();
      else if (action === "end") {
        // The conversation view replaces the microphone's own error line, so the failure is carried into voice feedback.
        this.voiceFeedback = microphoneFeedback(this.microphone.status);
        await this.voice.end();
      }
    } catch (error) {
      console.warn("Could not advance the voice conversation turn", error);
      await this.recoverVoiceTurn();
    } finally {
      this.voiceReconciling = false;
    }
  }
  /** Reopens listening after a drained reply, falling back to ending an unusable session. */
  private async resumeVoiceListening(): Promise<void> {
    this.voiceResumeRequested = true;
    if (await this.voice.resume()) return;
    // A reply that is still draining is benign: clear the marker so the next status change retries.
    if (this.voice.error === null) {
      this.voiceResumeRequested = false;
      return;
    }
    await this.recoverVoiceTurn();
  }
  /** Hands the finished voice turn to the ordinary send path, preserving it when it cannot be sent. */
  private async submitVoiceTurn(): Promise<void> {
    const transcript = voiceTurnTranscript(this.microphone.status);
    if (transcript === null) return;
    if (!this.canSend) {
      this.voiceFeedback =
        "A voice turn needs a reachable provider and a selected model. The transcript stays in your draft.";
      this.useMicrophoneTranscriptAsText();
      await this.voice.end();
      return;
    }
    if (this.prompt.trim().length > 0) {
      this.voiceFeedback = "Finish or clear your draft first · the voice turn was copied into it.";
      this.useMicrophoneTranscriptAsText();
      await this.voice.end();
      return;
    }
    this.voiceTurnSubmitted = true;
    this.voiceResumeRequested = false;
    this.voiceFeedback = "";
    if (!(await this.voice.armReply())) {
      this.voiceTurnSubmitted = false;
      // A capture that is still closing is benign and retried on the next status change; anything else ends a
      // session that cannot speak.
      if (this.voice.error === null) return;
      await this.recoverVoiceTurn();
      return;
    }
    this.prompt = transcript;
    if (await this.sendMessage()) return;
    this.voiceTurnSubmitted = false;
    this.voiceFeedback = "The voice turn was not sent. The transcript stays in your draft.";
    // The transcript is already the draft, so ending is the only recovery that cannot duplicate it.
    await this.voice.end();
  }
  /** Returns to listening when possible, otherwise ends the session so no dead microphone stays armed. */
  private async recoverVoiceTurn(): Promise<void> {
    this.voiceTurnSubmitted = false;
    if (!this.voice.status.active) return;
    // Both recovery commands clear the store's error, so keep the reason the turn failed visible.
    const reason = this.voice.error;
    if (await this.voice.resume()) return;
    await this.voice.end();
    if (reason !== null && this.voiceFeedback === "") this.voiceFeedback = reason;
  }
  /** Copies the current visible final transcript into the editable unsent composer draft. */
  useMicrophoneTranscriptAsText(): void {
    const result = buildTranscriptComposerDraft(this.prompt, this.microphone.status);
    if (!result.ok) {
      this.microphoneTranscriptDraftError = true;
      this.microphoneTranscriptDraftFeedback =
        result.reason === "limit_exceeded"
          ? "The transcript was not added because the combined draft exceeds the 32 KiB text limit."
          : "The transcript is no longer available to copy.";
      return;
    }
    this.prompt = result.draft;
    this.microphoneTranscriptDraftError = false;
    this.microphoneTranscriptDraftFeedback =
      result.mode === "appended"
        ? "Transcript appended to the editable draft. Nothing was sent."
        : "Transcript added to the editable draft. Nothing was sent.";
    void this.interaction.focusDraftAfterUpdate();
  }
  /** Discards the native capture and clears feedback about any earlier draft copy. */
  async discardMicrophoneCapture(): Promise<void> {
    await this.microphone.discard();
    this.clearMicrophoneTranscriptDraftFeedback();
  }
  /** Applies one native correction and clears feedback about any earlier draft copy. */
  async correctMicrophoneTranscript(turnIndex: number, text: string): Promise<void> {
    await this.microphone.correct(turnIndex, text);
    this.clearMicrophoneTranscriptDraftFeedback();
  }
  private clearMicrophoneTranscriptDraftFeedback(): void {
    this.microphoneTranscriptDraftFeedback = "";
    this.microphoneTranscriptDraftError = false;
  }
  /** Sends the draft or cancels the current stream according to generation state. */
  handleSendButton(): void {
    if (this.isGenerating) this.stopGenerating();
    else if (this.imageMode) void this.generateImage();
    else void this.sendMessage();
  }
  /** Routes the composer's keyboard submission through the same explicit action as its button. */
  handleComposerKeydown(event: KeyboardEvent): void {
    this.interaction.handleKeydown(event, () => this.handleSendButton());
  }
  /**
   * Restores a backup chosen in Settings. If the data was replaced but reloading it failed, the
   * pre-restore conversation is cleared from view: it may not exist in the restored data, and showing
   * it would pass it off as the restored state (#260). A cancelled restore keeps the current view. A failed
   * restore re-reads the status, since a failed rollback or a stopped worker pauses the store natively and the
   * recovery screen must show (#274, #275).
   */
  async restoreBackup(): Promise<void> {
    const messages = await this.history.restoreBackup();
    if (messages) this.messages = messages;
    else if (this.history.restoreReloadFailed) this.messages = [];
    else if (this.history.backupFailed) await this.recovery.recheckAfterFailedRestore(this.history);
  }
  /** Clears the active thread; its first submitted prompt creates durable storage. */
  async startNewChat(): Promise<void> {
    if (this.activeRunId) {
      if (this.activeGenerationKind === "image") void cancelImageGeneration(this.activeRunId);
      else void cancelChat(this.activeRunId);
    }
    // Retire the old run before any await, so a late event from it cannot land in the new blank chat.
    this.activeStage = IDLE_STAGE;
    this.generationRun += 1;
    this.isGenerating = false;
    this.activeRunId = null;
    this.activeAssistantId = null;
    this.cancellationRequested = false;
    this.activeGenerationKind = null;
    this.messages = [];
    if (this.speech.status.phase === "speaking") await this.speech.stop();
    await this.history.startNew();
    this.chatPrompt = "";
    this.imagePrompt = "";
    this.showSidebar = false;
    this.interaction.focusAfterUpdate();
  }
}
