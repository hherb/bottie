/** Reactive presentation state and actions for the Bottie conversation shell. */

import { invoke, isTauri } from "@tauri-apps/api/core";

import { applyAttachmentProcessingUpdateToMessages } from "#lib/attachment.ts";
import { DEFAULT_APPEARANCE, type AppearancePreferences } from "#lib/appearance.ts";
import { buildTranscriptComposerDraft, canUseTranscriptAsText } from "#lib/microphone.ts";
import {
  draftImageDeliveryBlocker,
  requestMessageForResponse,
  recordedAudioUnavailableReason,
  toggleReasoningEffort,
} from "#lib/chat.ts";
import { getProviderSettings, type ReasoningEffort, type Usage } from "#lib/inference.ts";
import { isKastellanPrompt } from "#lib/kastellan.ts";
import { INITIAL_MESSAGES, nextMessageId, type Message, type RuntimeInfo } from "#lib/presentation.ts";
import type { ConversationSearchResult, ProviderRunContext } from "#lib/storage.ts";
import { keepFailureReason } from "./conversation-presentation";
import { ConversationState } from "./conversation-state.svelte";
import { AttachmentState } from "./attachment-state.svelte";
import { RecoveryState } from "./recovery-state.svelte";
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
import { ToolPreferenceState } from "./tool-preferences";
import { GenerationRunState } from "./generation-run.svelte";
import { startChatGeneration } from "./chat-run";
import { ProviderSelectionState } from "./provider-selection-state.svelte";
import { ImageState } from "./image-state.svelte";
import { VoiceTurnState } from "./voice-turn-state.svelte";

/** Owns the reactive state and imperative actions shared by the page's presentation components. */
export class PageState {
  /** Local WebView presentation preference, kept outside native provider settings. */
  appearance = $state<AppearancePreferences>({ ...DEFAULT_APPEARANCE });
  messages = $state<Message[]>(isTauri() ? [] : INITIAL_MESSAGES.map((message) => ({ ...message })));
  private chatPrompt = $state("");
  private imagePrompt = $state("");
  /** Keeps each tab's draft independent while the conversation timeline remains shared. */
  get prompt(): string {
    return this.image.imageMode ? this.imagePrompt : this.chatPrompt;
  }
  /** Writes only the active tab's draft. */
  set prompt(value: string) {
    if (this.image.imageMode) this.imagePrompt = value;
    else this.chatPrompt = value;
  }
  /** The one chat or image run in flight, shared so either kind can be stopped or retired. */
  run = new GenerationRunState();
  /** Whether a chat or image run is in flight. */
  get isGenerating(): boolean {
    return this.run.isGenerating;
  }
  set isGenerating(value: boolean) {
    this.run.isGenerating = value;
  }
  isPersistingMessage = $state(false);
  showContext = $state(true);
  showSidebar = $state(false);
  showSettings = $state(false);
  runtime = $state<RuntimeInfo>({ name: "bottie", version: "preview", storage: "local", settingsReset: false });
  currentUsage = $state<Usage | null>(null);
  reasoningEffort = $state<ReasoningEffort>("off");
  microphoneTranscriptDraftFeedback = $state("");
  microphoneTranscriptDraftError = $state(false);
  tools = new ToolPreferenceState();
  memory = this.tools.memory;
  web = this.tools.web;
  email = this.tools.email;
  /** Selected provider and model, their discovery status, and the saved provider settings. */
  provider: ProviderSelectionState = new ProviderSelectionState(this);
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
  voice = new VoiceConversationState((status) => void this.voiceTurn.reconcile(status));
  /** Sends finished voice turns through `sendMessage` and reopens listening after each reply. */
  voiceTurn: VoiceTurnState = new VoiceTurnState(this);
  /** Image tab options, image runs and generated-image actions. */
  image: ImageState = new ImageState(this);
  /** `@kastellan:` requests, answered in the background into this page's timeline. */
  kastellan = new KastellanState({
    messages: () => this.messages,
    replaceMessages: (messages) => (this.messages = messages),
    activeConversationId: () => this.history.activeConversationId,
    isBusy: () => this.isGenerating || this.isPersistingMessage,
    reload: () => this.history.refreshAfterGeneration(),
    scrollToBottom: (behavior) => this.interaction.scrollToBottom(behavior),
  });

  /** Whether the current provider and model selection can accept a message. */
  get canSend(): boolean {
    return (
      this.provider.providerStatus === "available" && Boolean(this.provider.selectedModel) && !this.isPersistingMessage
    );
  }
  /** Whether the current local draft can remain editable independently from provider send readiness. */
  get canCompose(): boolean {
    return (
      !this.isPersistingMessage &&
      (this.image.imageMode || this.canSend || this.prompt.length > 0 || canUseTranscriptAsText(this.microphone.status))
    );
  }
  /** Whether app-shell shortcuts must stay off: a blocking screen or modal is up, or storage is not ready (#288). */
  get shortcutsBlocked(): boolean {
    return (
      !this.recovery.isReady ||
      this.commandPalette.open ||
      this.showSettings ||
      Boolean(this.pythonApproval.approval) ||
      this.firstRun.requiresSetup(this.provider.providerSettings)
    );
  }
  /** Whether every current image has a ready derivative and an explicitly vision-capable route. */
  get attachmentsCanSubmit(): boolean {
    return this.attachment.canSubmit(this.provider.selectedModel, this.history.conversationAttachments);
  }
  /** Whether an explicitly selected stopped recording can use the current provider route. */
  get audioCanSubmit(): boolean {
    return !this.microphone.sendAudio || this.audioUnavailableReason === null;
  }
  /** Path-free capability explanation for the current stopped recording. */
  get audioUnavailableReason(): string | null {
    return recordedAudioUnavailableReason(this.provider.selectedModel);
  }
  /** Whether branch-independent conversation images can be applied to a regenerated request. */
  get conversationAttachmentsCanSubmit(): boolean {
    return draftImageDeliveryBlocker(this.history.conversationAttachments, this.provider.selectedModel) === null;
  }
  /** Loads native runtime information, persisted settings, and available models. */
  async initialize(): Promise<void> {
    if (!isTauri()) {
      this.provider.providerError = {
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
      this.provider.providerSettings = await getProviderSettings();
      this.provider.selectedProviderId = this.provider.providerSettings.lastProviderId ?? "";
    } catch (error) {
      console.warn("Could not read provider settings", error);
    }
    void this.localImageAcquisition.initialize((status) => this.image.applyLocalImageAcquisitionStatus(status));
    if (!(await this.recovery.initialize())) {
      this.provider.providerStatus = "offline";
      return;
    }
    const [messages] = await Promise.all([
      this.history.initialize(),
      this.provider.refreshModels(),
      this.email.refresh(),
      this.microphone.initialize(),
      this.pythonApproval.initialize(),
      this.speech.initialize(),
    ]);
    this.messages = messages;
    this.tools.restore(this.provider.providerSettings, this.provider.toolAvailability);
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
  async openSearchResult(result: ConversationSearchResult): Promise<void> {
    if (this.isGenerating) return;
    if (this.speech.status.phase === "speaking") await this.speech.stop();
    const messages = await this.history.openSearchResult(result);
    if (messages) {
      this.messages = messages;
      this.showSidebar = false;
      await this.interaction.scrollToBottom("auto");
    }
  }
  /**
   * Saves the draft and hands it to the response path: Kastellan, or a chat run (`startChatGeneration`).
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
    let runContext: ProviderRunContext | null = null;
    this.isPersistingMessage = true;
    try {
      if (this.speech.status.phase === "speaking") await this.speech.stop();
      const submittedAttachments = this.attachment.beginSubmission();
      runContext = await this.history.persistUserMessage(
        submittedPrompt,
        submittedAttachments.map((attachment) => attachment.id),
      );
    } finally {
      // Also after an exception: the flag locks the composer, so the draft could be neither edited nor sent again.
      this.isPersistingMessage = false;
      if (!runContext) this.attachment.cancelSubmission();
    }
    if (!runContext) return false;
    const completedAttachments = this.attachment.finishSubmission();
    this.messages.push({
      id: nextMessageId(),
      storageId: runContext.requestMessageId,
      role: "user",
      content: submittedPrompt,
      attachments: completedAttachments,
    });
    this.prompt = "";
    this.clearMicrophoneTranscriptDraftFeedback();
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
  private async startResponse(runContext: ProviderRunContext, prompt: string): Promise<void> {
    if (isKastellanPrompt(prompt)) await this.kastellan.dispatch(runContext, prompt);
    else await startChatGeneration(this, runContext);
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

  /** Refreshes navigation after Rust has durably closed the response and provider run. */
  async finalizeNativeGeneration(run: number): Promise<void> {
    this.run.markFinalizing(run);
    this.isPersistingMessage = true;
    const live = this.messages.find((message) => message.id === this.run.activeAssistantId);
    const messages = await this.history.refreshAfterGeneration();
    if (messages) this.messages = keepFailureReason(messages, live);
    this.isPersistingMessage = false;
    this.run.finish(run);
  }

  /** Toggles the next request between no reasoning and low reasoning. */
  toggleReasoning(): void {
    if (!this.isGenerating) this.reasoningEffort = toggleReasoningEffort(this.reasoningEffort);
  }

  /** Requests cancellation while native orchestration retains the latest durable checkpoint. */
  stopGenerating(): void {
    if (this.run.cancellationRequested || this.run.finalizing) return;
    this.run.cancellationRequested = true;
    const runId = this.run.activeRunId;
    const reply = this.messages.find((message) => message.id === this.run.activeAssistantId);
    if (reply) reply.meta = "Stopping · saving partial response";
    if (runId) void this.sendStop(runId);
  }
  /**
   * Sends the stop for the active run. If the cancel fails, Stop works again and the run says so: a chat run in
   * its reply's meta, an image run in the Image tab's feedback line. A run that reached its terminal event while
   * the cancel was in flight keeps its final text instead (#296).
   */
  async sendStop(runId: string): Promise<void> {
    const run = this.run.generation;
    const assistantId = this.run.activeAssistantId;
    if ((await this.run.cancelActive(runId)) || !this.run.isCurrent(run) || this.run.finalizing) return;
    const notice = "Could not stop · press Stop to try again";
    if (this.run.kind === "image") this.image.imageFeedback = notice;
    const reply = this.messages.find((message) => message.id === assistantId);
    if (reply && this.run.activeAssistantId === assistantId) reply.meta = notice;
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
  /** Discards the native capture and clears feedback about any earlier draft copy or ended voice session. */
  async discardMicrophoneCapture(): Promise<void> {
    await this.microphone.discard();
    this.clearMicrophoneTranscriptDraftFeedback();
  }
  /** Applies one native correction and clears the feedback it makes stale; a refused one says so instead. */
  async correctMicrophoneTranscript(turnIndex: number, text: string): Promise<void> {
    if (await this.microphone.correct(turnIndex, text)) {
      this.clearMicrophoneTranscriptDraftFeedback();
      return;
    }
    this.microphoneTranscriptDraftError = true;
    this.microphoneTranscriptDraftFeedback = "The correction was not saved.";
  }
  /** Clears feedback about an earlier transcript copy or ended voice session, once a later action makes it stale. */
  clearMicrophoneTranscriptDraftFeedback(): void {
    this.microphoneTranscriptDraftFeedback = "";
    this.microphoneTranscriptDraftError = false;
    this.voiceTurn.clearEndedFeedback();
  }
  /** Sends the draft or cancels the current stream according to generation state. */
  handleSendButton(): void {
    if (this.isGenerating) this.stopGenerating();
    else if (this.image.imageMode) void this.image.generateImage();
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
    const messages = await this.history.backups.restoreBackup();
    if (messages) this.messages = messages;
    else if (this.history.backups.restoreReloadFailed) this.messages = [];
    else if (this.history.backups.backupFailed) await this.recovery.recheckAfterFailedRestore(this.history);
  }
  /** Clears the active thread; its first submitted prompt creates durable storage. */
  async startNewChat(): Promise<void> {
    // Retire the old run before any await, so a late event from it cannot land in the new blank chat.
    this.run.retire();
    this.messages = [];
    if (this.speech.status.phase === "speaking") await this.speech.stop();
    await this.history.startNew();
    this.chatPrompt = "";
    this.imagePrompt = "";
    this.clearMicrophoneTranscriptDraftFeedback();
    this.showSidebar = false;
    this.interaction.focusAfterUpdate();
  }
}
