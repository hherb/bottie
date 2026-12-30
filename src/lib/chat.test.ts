import { describe, expect, it } from "vitest";

import {
  attachmentDeliveryLabel,
  chatTurnsForMessages,
  composerAttachmentNote,
  completionMeta,
  conversationTitle,
  displayEndpoint,
  draftImageDeliveryBlocker,
  filterUsableModels,
  formatBytes,
  isCloudProvider,
  modelKey,
  nextResponseRating,
  persistedCompletionMeta,
  persistedMessagePresentation,
  requestMessageForResponse,
  recordedAudioUnavailableReason,
  resolveModelSelection,
  toggleReasoningEffort,
} from "./chat";
import type { ModelInfo, Usage } from "./inference";
import type { Message } from "./presentation";

const ollamaModel: ModelInfo = {
  providerId: "ollama",
  providerName: "Ollama",
  modelId: "gemma3:4b",
  displayName: "gemma3:4b",
  maxContextTokens: 131_072,
  loadState: "loaded",
  capabilities: {
    text: true,
    streaming: true,
    tools: false,
    vision: true,
    audio: false,
    embeddings: false,
  },
};

const omlxModel: ModelInfo = {
  ...ollamaModel,
  providerId: "omlx",
  providerName: "oMLX",
  modelId: "Qwen3.6-35B-A3B-8bit",
  displayName: "Qwen3.6-35B-A3B-8bit",
};

describe("chat presentation helpers", () => {
  it("builds collision-safe provider-qualified model keys", () => {
    expect(modelKey(ollamaModel)).toBe("ollama:gemma3:4b");
  });

  it("derives a bounded single-line title from the first prompt", () => {
    expect(conversationTitle("  A durable\n\nconversation   title  ")).toBe("A durable conversation title");
    expect(conversationTitle("x".repeat(100))).toHaveLength(80);
  });

  it("formats loopback endpoints and binary file sizes", () => {
    expect(displayEndpoint("http://127.0.0.1:11434/")).toBe("127.0.0.1:11434");
    expect(formatBytes(1_023)).toBe("1023 B");
    expect(formatBytes(1_024)).toBe("1 KB");
    expect(formatBytes(1_572_864)).toBe("1.5 MB");
  });

  it("does not mislabel an empty native-preview selection as a cloud route", () => {
    expect(isCloudProvider("")).toBe(false);
    expect(isCloudProvider("ollama")).toBe(false);
    expect(isCloudProvider("openai")).toBe(true);
    expect(isCloudProvider("anthropic")).toBe(true);
  });

  it("reports elapsed time and optional output usage", () => {
    const usage: Usage = { inputTokens: 12, outputTokens: 7, costUsd: null };
    expect(completionMeta(1_000, 2_250, usage)).toBe("1.3s · 7 tokens");
    expect(completionMeta(1_000, 2_250, null)).toBe("1.3s · usage unavailable");
  });

  it("reconstructs completion metadata from durable provider-run timestamps", () => {
    const usage: Usage = { inputTokens: 18, outputTokens: 9, costUsd: 0.0025 };
    expect(persistedCompletionMeta(10_000, 11_250, usage)).toBe("1.3s · 9 tokens · $0.0025");
    expect(persistedCompletionMeta(10_000, null, usage)).toBeUndefined();
    // A reply cut at the output-token limit says so first, live and after a reload (#351).
    expect(completionMeta(1_000, 2_250, null, true)).toBe("Stopped at the output limit · 1.3s · usage unavailable");
    expect(persistedCompletionMeta(10_000, 11_250, usage, true)).toBe(
      "Stopped at the output limit · 1.3s · 9 tokens · $0.0025",
    );
  });

  it("labels recovered interruption and terminal partial-response states", () => {
    expect(persistedMessagePresentation("partial", "interrupted", true)).toEqual({
      fallbackText: undefined,
      meta: "Interrupted · saved partial response",
      error: true,
      retryable: true,
    });
    expect(persistedMessagePresentation("partial", "interrupted", false).fallbackText).toBe(
      "Generation interrupted before any response was saved.",
    );
    expect(persistedMessagePresentation("cancelled", null, false).fallbackText).toBe("Generation stopped.");
    expect(persistedMessagePresentation("failed", "timeout", false).meta).toBe(
      "Generation failed · saved partial response",
    );
    expect(persistedMessagePresentation("cancelled", null, true).retryable).toBe(true);
    expect(persistedMessagePresentation("failed", "server", true).retryable).toBe(true);
    expect(persistedMessagePresentation("failed", "invalid_request", true).retryable).toBe(false);
    expect(persistedMessagePresentation("failed", "internal", true).retryable).toBe(false);
    expect(persistedMessagePresentation("final", null, true).retryable).toBe(false);
  });

  it("finds the persisted user request immediately preceding a response", () => {
    const messages = [
      { id: 1, storageId: "request", role: "user" as const, content: "Question" },
      { id: 2, storageId: "response", role: "assistant" as const, content: "Answer" },
    ];

    expect(requestMessageForResponse(messages, 2)).toEqual(messages[0]);
    expect(requestMessageForResponse(messages, 1)).toBeUndefined();
    expect(requestMessageForResponse(messages, 99)).toBeUndefined();
  });

  it("selects a response rating and clears an already active choice", () => {
    expect(nextResponseRating(null, "good")).toBe("good");
    expect(nextResponseRating("poor", "good")).toBe("good");
    expect(nextResponseRating("good", "good")).toBeNull();
  });

  it("keeps only meaningful successful messages in provider context", () => {
    expect(
      chatTurnsForMessages([
        { id: 1, role: "user", content: "Question" },
        { id: 2, role: "assistant", content: "Partial failure", error: true, retryable: true },
        { id: 3, role: "assistant", content: "   " },
        { id: 4, role: "assistant", content: "Answer" },
      ]),
    ).toEqual([
      { role: "user", content: [{ type: "text", text: "Question" }] },
      { role: "assistant", content: [{ type: "text", text: "Answer" }] },
    ]);
  });

  it("keeps only streaming text models", () => {
    const embeddingModel: ModelInfo = {
      ...ollamaModel,
      modelId: "nomic-embed-text",
      capabilities: { ...ollamaModel.capabilities, text: false, streaming: false, embeddings: true },
    };
    expect(filterUsableModels([ollamaModel, embeddingModel])).toEqual([ollamaModel]);
  });

  it("explains image delivery for vision and text-only selections", () => {
    const image = {
      id: "image",
      name: "diagram.png",
      size: "12 KB",
      kind: "image" as const,
      mimeType: "image/png",
      previewUrl: null,
      extraction: {
        state: "unsupported" as const,
        format: null,
        characterCount: null,
        pageCount: null,
        errorCode: null,
      },
      indexing: { state: "unsupported" as const },
      normalization: {
        state: "ready" as const,
        format: "png" as const,
        width: 20,
        height: 10,
        byteSize: 100,
        errorCode: null,
      },
    };
    const textModel = {
      ...ollamaModel,
      capabilities: { ...ollamaModel.capabilities, vision: false },
    };

    expect(attachmentDeliveryLabel(image, ollamaModel)).toBe("Included with vision requests");
    expect(attachmentDeliveryLabel(image, undefined)).toBe("Not sent · choose a vision model");
    expect(attachmentDeliveryLabel(image, textModel)).toBe("Not sent · selected model is text-only");
    expect(draftImageDeliveryBlocker([image], ollamaModel)).toBeNull();
    expect(draftImageDeliveryBlocker([image], textModel)).toBe(
      "The selected model is text-only. Choose a vision model or remove the image.",
    );
    expect(composerAttachmentNote([image], ollamaModel)).toBe(
      "Normalized images will be sent to the selected vision model.",
    );
    expect(composerAttachmentNote([image], undefined)).toBe("Choose a vision-capable model to send normalized images.");

    const response: Message = {
      id: 2,
      role: "assistant",
      content: "",
      generatedAssets: [
        {
          id: "asset-1",
          ordinal: 0,
          status: "completed",
          mediaType: "image/png",
          width: 64,
          height: 64,
          byteSize: 4_096,
          providerId: "qwen-image",
          modelId: "qwen-image-2.0-2026-03-03",
          execution: "cloud",
          seed: null,
          errorCode: null,
          createdAtMs: 1,
          sources: [
            {
              ordinal: 0,
              sourceType: "attachment",
              sourceId: image.id,
              mediaType: "image/png",
              width: 64,
              height: 64,
              byteSize: 4_096,
            },
          ],
          previewUrl: "bottie-generated-asset://asset-1",
        },
      ],
    };
    expect(attachmentDeliveryLabel(image, textModel, response)).toBe(
      "Included in Alibaba Model Studio image edit · qwen-image-2.0-2026-03-03",
    );
  });

  it("waits for current-draft image normalization and keeps documents local", () => {
    const pendingImage = {
      id: "pending",
      name: "photo.jpg",
      size: "12 KB",
      kind: "image" as const,
      mimeType: "image/jpeg",
      previewUrl: null,
      extraction: {
        state: "unsupported" as const,
        format: null,
        characterCount: null,
        pageCount: null,
        errorCode: null,
      },
      indexing: { state: "unsupported" as const },
      normalization: {
        state: "pending" as const,
        format: null,
        width: null,
        height: null,
        byteSize: null,
        errorCode: null,
      },
    };
    const document = {
      ...pendingImage,
      id: "doc",
      kind: "file" as const,
      mimeType: "application/pdf",
    };

    expect(draftImageDeliveryBlocker([pendingImage], ollamaModel)).toBe(
      "Wait for image normalization to finish before sending.",
    );
    expect(composerAttachmentNote([document], ollamaModel)).toBe(
      "Document attachments stay linked locally; only your text is sent.",
    );
  });

  it("gates recorded-audio delivery on an explicitly audio-capable model", () => {
    const audioModel = {
      ...ollamaModel,
      providerId: "openai" as const,
      capabilities: { ...ollamaModel.capabilities, audio: true },
    };

    expect(recordedAudioUnavailableReason(undefined)).toBe("Choose an audio-capable model to send this recording.");
    expect(recordedAudioUnavailableReason(ollamaModel)).toBe(
      "The selected model does not advertise audio input support.",
    );
    expect(recordedAudioUnavailableReason(audioModel)).toBeNull();
  });

  it("prefers a remembered provider and model when both remain available", () => {
    expect(resolveModelSelection([ollamaModel, omlxModel], "", "omlx", omlxModel.modelId)).toEqual({
      providerId: "omlx",
      models: [omlxModel],
      selectedModelKey: modelKey(omlxModel),
    });
  });

  it("falls back deterministically when remembered selection is unavailable", () => {
    expect(resolveModelSelection([ollamaModel, omlxModel], "ollama", "omlx", "missing")).toEqual({
      providerId: "ollama",
      models: [ollamaModel],
      selectedModelKey: modelKey(ollamaModel),
    });
  });

  it("toggles reasoning between the safe off and low-effort states", () => {
    expect(toggleReasoningEffort("off")).toBe("low");
    expect(toggleReasoningEffort("low")).toBe("off");
  });
});
