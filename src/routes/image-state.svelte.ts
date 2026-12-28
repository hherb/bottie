/** Image composer options, image generation runs and generated-image actions for the conversation page. */

import { isTauri } from "@tauri-apps/api/core";

import type { LocalImageAcquisitionStatus, LocalImageAvailabilityMetadata } from "#lib/local-image.ts";
import {
  providerErrorFromUnknown,
  startImageEditing as invokeImageEditing,
  startImageGeneration as invokeImageGeneration,
  retryImageGeneration as invokeImageGenerationRetry,
  validateQwenImageConfiguration,
  type ImageEditingSourceRequest,
  type ImageGenerationEvent,
} from "#lib/inference.ts";
import {
  imageGenerationRequestOptions,
  prepareImageEditingSources,
  prepareImageGenerationPrompt,
  type ImageGenerationExecution,
  type ImageGenerationSize,
  type ImageGenerationResolution,
} from "#lib/image-generation.ts";
import { defaultImageResolution } from "#lib/image-options.ts";
import { nextMessageId, type GeneratedAsset } from "#lib/presentation.ts";
import type { ProviderRunContext, StoredMessage } from "#lib/storage.ts";
import { storedMessageToPresentation } from "./conversation-presentation";
import { sendNativeCancel } from "./generation-run.svelte";
import type { PageState } from "./page-state.svelte";

/** The parts of the page an image run reads and changes: the shared timeline, draft, run and storage. */
export type ImageStateHost = Pick<
  PageState,
  | "messages"
  | "prompt"
  | "isPersistingMessage"
  | "provider"
  | "attachment"
  | "history"
  | "interaction"
  | "speech"
  | "microphone"
  | "run"
  | "localImageAcquisition"
  | "localImageWorkerImport"
  | "finalizeNativeGeneration"
  | "sendStop"
>;

/** Owns the Image tab's options and the image runs started from it; the page owns the shared timeline. */
export class ImageState {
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

  private activeImageExecution: ImageGenerationExecution = "cloud";
  private activeImageEditing = false;

  constructor(private readonly page: ImageStateHost) {}

  /** Whether the explicit selected image route and any ordered draft sources are ready. */
  get canGenerateImage(): boolean {
    return (
      isTauri() &&
      !this.page.run.isGenerating &&
      !this.page.isPersistingMessage &&
      !this.page.microphone.isActive &&
      prepareImageEditingSources(this.imageExecution, this.page.attachment.items, this.selectedGeneratedImageSources)
        .ok &&
      (this.imageExecution === "cloud" || this.localImageAvailability?.availability === "ready")
    );
  }
  /** Path-free draft guidance for text-to-image generation or ordered reference-image editing. */
  get imageAttachmentNote(): string {
    const prepared = prepareImageEditingSources(
      this.imageExecution,
      this.page.attachment.items,
      this.selectedGeneratedImageSources,
    );
    if (!prepared.ok) return prepared.message;
    if (prepared.sources.length === 0) return "Image generation is explicit and separate from ordinary chat send.";
    return `${prepared.sources.length} ready reference image${prepared.sources.length === 1 ? "" : "s"} will be sent in visible order.`;
  }
  /** Completed current-lineage assets retained in the user's explicit selection order. */
  get selectedGeneratedImageSources(): GeneratedAsset[] {
    const completed = new Map<string, GeneratedAsset>();
    for (const message of this.page.messages) {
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
      !this.page.run.isGenerating &&
      !this.page.isPersistingMessage &&
      this.page.attachment.items.length + this.selectedGeneratedImageSources.length < 3
    );
  }

  /** Adds or removes one visible completed generated image from the current Cloud edit draft. */
  toggleGeneratedImageSource(assetId: string): void {
    if (this.page.run.isGenerating || this.page.isPersistingMessage) return;
    if (this.selectedGeneratedImageSourceIds.includes(assetId)) {
      this.selectedGeneratedImageSourceIds = this.selectedGeneratedImageSourceIds.filter((id) => id !== assetId);
      return;
    }
    if (!this.canSelectGeneratedImageSource) return;
    const candidate = this.page.messages
      .flatMap((message) => message.generatedAssets ?? [])
      .find((asset) => asset.id === assetId && asset.status === "completed");
    if (!candidate) return;
    const prepared = prepareImageEditingSources(this.imageExecution, this.page.attachment.items, [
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
    if (this.page.run.isGenerating || this.page.isPersistingMessage || this.page.microphone.isActive) return;
    this.imageMode = !this.imageMode;
    if (!this.imageMode) this.selectedGeneratedImageSourceIds = [];
    this.page.interaction.resizeComposer();
  }

  /** Selects one explicit image backend and removes Cloud-only generated references from Local 2512. */
  setImageExecution(execution: ImageGenerationExecution): void {
    this.imageExecution = execution;
    if (execution === "local") this.selectedGeneratedImageSourceIds = [];
  }

  /** Reuses readiness captured by the acquisition coordinator's one serialized native inspection. */
  applyLocalImageAcquisitionStatus(status: LocalImageAcquisitionStatus): void {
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
    if (!metadata || this.page.run.isGenerating) return;
    await this.page.localImageWorkerImport.start(
      metadata,
      (availability) => (this.localImageAvailability = availability),
      () => this.page.localImageAcquisition.refresh(),
    );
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
      this.page.attachment.items,
      this.selectedGeneratedImageSources,
    );
    if (!preparedSources.ok) {
      this.imageFeedback = preparedSources.message;
      return;
    }
    const preparedPrompt = prepareImageGenerationPrompt(this.page.prompt, localModelId);
    if (!preparedPrompt.ok) {
      this.page.provider.providerError = {
        code: "invalid_request",
        message: preparedPrompt.message,
        retryable: false,
      };
      this.imageFeedback = preparedPrompt.message;
      return;
    }
    const submittedPrompt = preparedPrompt.prompt;
    this.page.isPersistingMessage = true;
    this.page.attachment.beginSubmission();
    if (execution === "cloud") {
      this.imageFeedback = "Checking the saved cloud image setup…";
      try {
        await validateQwenImageConfiguration(this.page.provider.providerSettings.qwenImageBaseUrl);
      } catch (error) {
        const normalized = providerErrorFromUnknown(error);
        this.page.provider.providerError = normalized;
        this.imageFeedback = normalized.message;
        this.page.attachment.cancelSubmission();
        this.page.isPersistingMessage = false;
        return;
      }
    }
    this.imageFeedback = "Saving the image prompt locally…";
    if (this.page.speech.status.phase === "speaking") await this.page.speech.stop();
    const attachmentIds = preparedSources.sources.flatMap((source) =>
      source.sourceType === "attachment" ? [source.sourceId] : [],
    );
    const runContext = await this.page.history.persistUserMessage(submittedPrompt, attachmentIds);
    this.page.isPersistingMessage = false;
    if (!runContext) {
      this.page.attachment.cancelSubmission();
      this.imageFeedback = "The image prompt could not be saved.";
      return;
    }
    const completedAttachments = this.page.attachment.finishSubmission();
    this.page.messages.push({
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
    this.page.prompt = "";
    this.page.attachment.clear();
    this.selectedGeneratedImageSourceIds = [];
    this.page.interaction.resizeComposer();
  }

  /** Starts one native image run and reports whether the native boundary accepted it. */
  private async startImageGeneration(
    runContext: ProviderRunContext,
    prompt: string,
    execution: ImageGenerationExecution,
    sources: ImageEditingSourceRequest[],
    localModelId: string | undefined,
    options: ReturnType<typeof imageGenerationRequestOptions>,
  ): Promise<boolean> {
    this.page.provider.providerError = null;
    this.activeImageExecution = execution;
    this.activeImageEditing = sources.length > 0;
    this.imageFeedback = this.activeImageEditing
      ? "Starting the disclosed hosted image edit…"
      : this.activeImageExecution === "local"
        ? "Starting the disclosed local generation…"
        : "Starting the disclosed cloud generation…";
    const run = this.page.run.begin("image");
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
      if (!this.page.run.isCurrent(run)) {
        await sendNativeCancel("image", accepted.runId);
        return false;
      }
      if (this.page.run.activeRunId === null) this.page.run.activeRunId = accepted.runId;
      if (!this.page.messages.some((message) => message.storageId === accepted.message.id)) {
        this.applyGeneratedMessage(accepted.message);
      }
      if (this.page.run.cancellationRequested) await this.page.sendStop(accepted.runId);
      return true;
    } catch (error) {
      if (!this.page.run.isCurrent(run)) return false;
      const normalized = providerErrorFromUnknown(error);
      this.page.provider.providerError = normalized;
      this.imageFeedback = normalized.message;
      this.page.run.finish(run);
      return nativeAccepted;
    }
  }

  /** Applies path-free progress and already-durable terminal image messages. */
  private handleImageGenerationEvent(event: ImageGenerationEvent, run: number): void {
    if (!this.page.run.isCurrent(run)) return;
    this.page.run.activeRunId = event.runId;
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
      void this.page.finalizeNativeGeneration(run);
    } else if (event.type === "cancelled") {
      this.applyGeneratedMessage(event.message);
      this.imageFeedback = "Image generation cancelled; temporary bytes were discarded.";
      void this.page.finalizeNativeGeneration(run);
    } else {
      if (event.message) this.applyGeneratedMessage(event.message);
      this.page.provider.providerError = event.error;
      this.imageFeedback = event.error.message;
      void this.page.finalizeNativeGeneration(run);
    }
  }

  /** Retries one selected failed or cancelled image response from its native durable request. */
  async retryGeneratedImage(responseId: number): Promise<void> {
    if (this.page.run.isGenerating) return;
    const response = this.page.messages.find(
      (message) =>
        message.id === responseId &&
        message.role === "assistant" &&
        message.storageId &&
        message.generatedAssets?.length &&
        message.generatedAssets.every((asset) => asset.status === "failed" || asset.status === "cancelled"),
    );
    if (!response?.storageId) return;
    this.page.provider.providerError = null;
    this.activeImageExecution = response.generatedAssets?.[0]?.execution ?? "cloud";
    this.activeImageEditing = Boolean(response.generatedAssets?.some((asset) => asset.sources.length > 0));
    this.imageFeedback = this.activeImageEditing
      ? "Retrying the saved image edit…"
      : "Retrying the saved image request…";
    const run = this.page.run.begin("image");
    try {
      const accepted = await invokeImageGenerationRetry({ messageId: response.storageId }, (event) =>
        this.handleImageGenerationEvent(event, run),
      );
      if (!this.page.run.isCurrent(run)) {
        await sendNativeCancel("image", accepted.runId);
        return;
      }
      if (this.page.run.activeRunId === null) this.page.run.activeRunId = accepted.runId;
      if (!this.page.messages.some((message) => message.storageId === accepted.message.id)) {
        this.applyGeneratedMessage(accepted.message);
      }
      if (this.page.run.cancellationRequested) await this.page.sendStop(accepted.runId);
    } catch (error) {
      if (!this.page.run.isCurrent(run)) return;
      const normalized = providerErrorFromUnknown(error);
      this.page.provider.providerError = normalized;
      this.imageFeedback = normalized.message;
      this.page.run.finish(run);
    }
  }

  /** Opens one completed generated image through the native default viewer. */
  async openGeneratedImage(assetId: string): Promise<void> {
    const outcome = await this.page.history.openGeneratedImage(assetId);
    this.imageFeedback =
      outcome?.status === "opened" ? "Opened generated image." : (this.page.history.storageError?.message ?? "");
  }

  /** Exports one completed generated image without receiving its destination path. */
  async exportGeneratedImage(assetId: string): Promise<void> {
    const outcome = await this.page.history.exportGeneratedImage(assetId);
    if (outcome?.status === "saved") {
      this.imageFeedback = `Exported ${outcome.fileName ?? "generated image"}.`;
    } else if (this.page.history.storageError) {
      this.imageFeedback = this.page.history.storageError.message;
    }
  }

  /** Applies one native-confirmed generated-image deletion to the visible selected lineage. */
  async deleteGeneratedImage(assetId: string): Promise<void> {
    if (this.page.run.isGenerating) return;
    const messages = await this.page.history.deleteGeneratedImage(assetId);
    if (messages) {
      this.page.messages = messages;
      this.imageFeedback = "Deleted generated image.";
    } else if (this.page.history.storageError) {
      this.imageFeedback = this.page.history.storageError.message;
    }
  }

  /** Inserts or replaces one assistant image message by its opaque durable identity. */
  private applyGeneratedMessage(stored: StoredMessage): void {
    const message = storedMessageToPresentation(stored);
    const index = this.page.messages.findIndex((candidate) => candidate.storageId === stored.id);
    if (index === -1) this.page.messages.push(message);
    else this.page.messages[index] = { ...message, id: this.page.messages[index].id };
    void this.page.interaction.scrollToBottom("auto");
  }
}
