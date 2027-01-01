/** Starts one chat run for an already-saved request and applies its stream events to the page. */

import { chatTurnsForMessages, completionMeta } from "#lib/chat.ts";
import { providerErrorFromUnknown, startChat, type StreamEvent } from "#lib/inference.ts";
import { nextMessageId } from "#lib/presentation.ts";
import type { ProviderRunContext } from "#lib/storage.ts";
import { sendNativeCancel, STARTING_STAGE, STREAMING_STAGE } from "./generation-run.svelte";
import type { PageState } from "./page-state.svelte";

/** The parts of the page a chat run reads and changes. */
export type ChatRunHost = Pick<
  PageState,
  | "run"
  | "messages"
  | "provider"
  | "currentUsage"
  | "reasoningEffort"
  | "memory"
  | "web"
  | "email"
  | "microphone"
  | "interaction"
  | "finalizeNativeGeneration"
  | "sendStop"
>;

/** Starts provider generation from one already-persisted request on the selected branch. */
export async function startChatGeneration(page: ChatRunHost, runContext: ProviderRunContext): Promise<void> {
  const run = page.run.begin("chat");
  page.run.activeStage = STARTING_STAGE;
  page.currentUsage = null;
  page.provider.providerError = null;
  const model = page.provider.selectedModel;
  const requestMessages = chatTurnsForMessages(page.messages);
  const assistantId = nextMessageId();
  page.run.activeAssistantId = assistantId;
  page.messages.push({
    id: assistantId,
    role: "assistant",
    content: "",
    model: model ? `${model.displayName} · ${model.providerName}` : "Selected model",
    retryable: false,
  });
  const startedAt = performance.now();
  await page.interaction.scrollToBottom();

  try {
    const chatRun = await startChat(
      {
        providerId: model!.providerId,
        modelId: model!.modelId,
        messages: requestMessages,
        memoryEnabled: page.memory.enabled,
        webEnabled: page.web.enabled,
        emailEnabled: page.email.enabled,
        audioEnabled: page.microphone.sendAudio,
        retainAudio: page.microphone.retainAudio,
        settings: { reasoningEffort: page.reasoningEffort },
      },
      runContext,
      (event) => handleStreamEvent(page, event, run, assistantId, startedAt),
    );
    if (page.run.isCurrent(run)) {
      page.run.activeRunId = chatRun.runId;
      await page.microphone.refreshAfterSubmission();
      // Neither cancel throws, so a failed one never marks this still-running reply as failed.
      if (page.run.cancellationRequested) await page.sendStop(chatRun.runId);
    } else await sendNativeCancel("chat", chatRun.runId);
  } catch (error) {
    if (!page.run.isCurrent(run)) return;
    const normalized = providerErrorFromUnknown(error);
    const reply = page.messages.find((message) => message.id === assistantId);
    if (reply) {
      reply.content = normalized.message;
      reply.meta = undefined; // drop a Stop text written before the start was refused (#298)
      reply.error = true;
      reply.retryable = normalized.retryable;
    }
    page.provider.providerError = normalized;
    if (normalized.code === "unavailable") page.provider.providerStatus = "offline";
    await page.finalizeNativeGeneration(run);
  }
}

/** Applies one normalized provider event to the active assistant response. */
function handleStreamEvent(
  page: ChatRunHost,
  event: StreamEvent,
  run: number,
  assistantId: number,
  startedAt: number,
): void {
  if (!page.run.isCurrent(run)) return;
  page.run.activeRunId = event.runId;
  const reply = page.messages.find((message) => message.id === assistantId);
  if (!reply) return;
  if (event.type === "started") {
    page.run.activeStage = STREAMING_STAGE;
  } else if (event.type === "text_delta") {
    reply.content += event.delta;
    void page.interaction.scrollToBottom("auto");
  } else if (event.type === "reasoning_delta") {
    reply.reasoning = (reply.reasoning ?? "") + event.delta;
    void page.interaction.scrollToBottom("auto");
  } else if (event.type === "usage_updated") {
    page.currentUsage = event.usage;
  } else if (event.type === "output_limit_reached") {
    reply.outputLimitReached = true;
  } else if (event.type === "completed") {
    page.currentUsage = event.usage ?? page.currentUsage;
    reply.meta = completionMeta(startedAt, performance.now(), page.currentUsage, reply.outputLimitReached);
    reply.retryable = false;
    void page.finalizeNativeGeneration(run);
  } else if (event.type === "cancelled") {
    if (reply.content === "") reply.content = "Generation stopped.";
    reply.meta = "Stopped · partial response";
    reply.retryable = true;
    void page.finalizeNativeGeneration(run);
  } else if (event.type === "failed") {
    // A failed run has no closing line of its own, so drop a Stop text ("Stopping…", "Could not stop…") that a
    // Stop pressed before the failure left here. Without this it stays if the history refresh returns nothing (#298).
    reply.meta = undefined;
    reply.error = true;
    reply.retryable = event.error.retryable;
    reply.content = reply.content
      ? `${reply.content}\n\nGeneration stopped: ${event.error.message}`
      : event.error.message;
    page.provider.providerError = event.error;
    if (event.error.code === "unavailable") page.provider.providerStatus = "offline";
    void page.finalizeNativeGeneration(run);
  }
}
