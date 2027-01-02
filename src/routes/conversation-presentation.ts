/** Pure reconstruction of durable native messages for the conversation surface. */

import { persistedCompletionMeta, persistedMessagePresentation } from "#lib/chat.ts";
import { nextMessageId, type Message } from "#lib/presentation.ts";
import { convertFileSrc } from "@tauri-apps/api/core";

import { kastellanResponsePresentation } from "#lib/kastellan.ts";
import { storedAttachmentToPresentation, type StoredMessage } from "#lib/storage.ts";

/** Maps one durable record into the richer ephemeral presentation shape. */
export function storedMessageToPresentation(message: StoredMessage): Message {
  const model = message.modelId && message.providerId ? `${message.modelId} · ${message.providerId}` : undefined;
  const completedMeta = message.providerRun
    ? persistedCompletionMeta(
        message.providerRun.startedAtMs,
        message.providerRun.completedAtMs,
        message.providerRun.usage,
        message.providerRun.outputLimitReached,
      )
    : undefined;
  const hasContent = message.text.length > 0 || Boolean(message.reasoning);
  const presentation = persistedMessagePresentation(message.state, message.providerRun?.errorCode ?? null, hasContent);
  const kastellan = kastellanResponsePresentation(message);
  return {
    id: nextMessageId(),
    storageId: message.id,
    role: message.role,
    content: message.text || presentation.fallbackText || "",
    reasoning: kastellan ? kastellan.reasoning : (message.reasoning ?? undefined),
    model: kastellan?.model ?? model,
    meta: kastellan?.meta ?? presentation.meta ?? completedMeta,
    error: presentation.error,
    retryable: presentation.retryable,
    rating: message.rating ?? undefined,
    toolInvocations: message.providerRun?.toolInvocations,
    attachments: message.attachments.map(storedAttachmentToPresentation),
    kastellan: kastellan?.live,
    generatedAssets: message.generatedAssets.map((asset) => ({
      ...asset,
      previewUrl: asset.status === "completed" ? convertFileSrc(asset.id, "bottie-generated-asset") : null,
    })),
  };
}

/**
 * Keeps why a reply failed when the history reload replaces the `live` reply (#361).
 *
 * The store has only an error code for a failed run, and no reply at all for one that was refused before it began. The
 * reason is not stored, because a provider's message may quote the request or a key; the next reload drops it.
 */
export function keepFailureReason(reloaded: Message[], live: Message | undefined): Message[] {
  if (!live?.error) return reloaded;
  const stored = reloaded.at(-1);
  if (stored?.role !== "assistant") return [...reloaded, live];
  return stored.error ? [...reloaded.slice(0, -1), { ...stored, content: live.content }] : reloaded;
}
