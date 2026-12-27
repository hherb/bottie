import { describe, expect, it, vi } from "vitest";

import { modelKey } from "#lib/chat.ts";
import type { ModelInfo } from "#lib/inference.ts";
import { MAX_COMPOSER_DRAFT_BYTES } from "#lib/microphone.ts";

import { PageState } from "./page-state.svelte";

const imageInference = vi.hoisted(() => ({
  startImageGeneration: vi.fn(),
  startImageEditing: vi.fn(),
  validateQwenImageConfiguration: vi.fn(),
}));

vi.mock("#lib/inference.ts", async (importOriginal) => ({
  ...(await importOriginal<typeof import("#lib/inference.ts")>()),
  ...imageInference,
}));

const LOCAL_MODEL: ModelInfo = {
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
    vision: false,
    audio: false,
    embeddings: false,
  },
};

describe("PageState message submission", () => {
  it("guards duplicate submission before awaiting local playback shutdown", async () => {
    const state = new PageState();
    state.prompt = "Send this once";
    state.attachment.items = [];
    state.provider.providerStatus = "available";
    state.provider.models = [LOCAL_MODEL];
    state.provider.selectedModelKey = modelKey(LOCAL_MODEL);
    state.speech.status = {
      phase: "speaking",
      selectedVoiceId: "local-voice-001",
      errorCode: null,
      latency: { playbackAcceptedMs: 12, outputLatencyMs: null },
    };

    let resolveStop = () => {};
    const stop = vi.spyOn(state.speech, "stop").mockImplementation(
      () =>
        new Promise<boolean>((resolve) => {
          resolveStop = () => resolve(true);
        }),
    );
    const persist = vi.spyOn(state.history, "persistUserMessage").mockResolvedValue(null);

    const firstSubmission = state.sendMessage();
    expect(state.isPersistingMessage).toBe(true);
    const duplicateSubmission = state.sendMessage();
    expect(stop).toHaveBeenCalledTimes(1);

    resolveStop();
    await Promise.all([firstSubmission, duplicateSubmission]);

    expect(persist).toHaveBeenCalledOnce();
    expect(state.isPersistingMessage).toBe(false);
  });
});

describe("PageState image execution", () => {
  it("clears both composer drafts when starting a new conversation", async () => {
    const state = new PageState();
    state.prompt = "Old chat";
    state.image.toggleImageMode();
    state.prompt = "Old image";
    vi.spyOn(state.history, "startNew").mockResolvedValue();
    await state.startNewChat();
    expect(state.prompt).toBe("");
    state.image.toggleImageMode();
    expect(state.prompt).toBe("");
  });
  it("keeps tab drafts independent and prevents switching during submission", () => {
    const state = new PageState();
    state.prompt = "Chat draft";
    state.image.toggleImageMode();
    expect(state.prompt).toBe("");
    state.prompt = "Image draft";
    state.image.toggleImageMode();
    expect(state.prompt).toBe("Chat draft");
    state.image.toggleImageMode();
    expect(state.prompt).toBe("Image draft");
    state.isPersistingMessage = true;
    state.image.toggleImageMode();
    expect(state.image.imageMode).toBe(true);
  });
  it("binds a local request to the model disclosed before asynchronous prompt persistence", async () => {
    const runtime = globalThis as typeof globalThis & { isTauri?: boolean };
    const previous = runtime.isTauri;
    runtime.isTauri = true;
    imageInference.startImageGeneration.mockResolvedValue({
      runId: "local-image-run",
      message: pendingAssistantMessage("local-image"),
    });
    try {
      const state = new PageState();
      state.image.imageMode = true;
      state.image.imageExecution = "local";
      state.prompt = "A blue robot";
      state.image.imageSize = "landscape";
      state.image.imageResolution = "medium";
      state.image.localImageAvailability = {
        modelId: "ddalcu/Qwen-Image-2.1-MLX-Serve-8bit",
        packageId: "ddalcu/Qwen-Image-2.1-MLX-Serve-8bit",
        runtimeId: "mlx-serve@external",
        license: "LicenseRef-Qwen-Research",
        sourceRevision: "server-managed",
        expectedDiskBytes: 0,
        workerExpectedDiskBytes: 0,
        requiredMemoryBytes: 0,
        availability: "ready",
      };
      vi.spyOn(state.history, "persistUserMessage").mockImplementation(async () => {
        state.image.imageSize = "portrait";
        state.image.imageResolution = "large";
        state.image.localImageAvailability = {
          ...state.image.localImageAvailability!,
          modelId: "Qwen/Qwen-Image-2512",
        };
        return { conversationId: "conversation", requestMessageId: "request" };
      });
      await state.image.generateImage();
      expect(imageInference.startImageGeneration).toHaveBeenCalledWith(
        {
          conversationId: "conversation",
          requestMessageId: "request",
          prompt: "A blue robot",
          width: 1152,
          height: 768,
          count: 1,
          execution: "local",
          localModelId: "ddalcu/Qwen-Image-2.1-MLX-Serve-8bit",
        },
        expect.any(Function),
      );
    } finally {
      if (previous === undefined) Reflect.deleteProperty(runtime, "isTauri");
      else runtime.isTauri = previous;
    }
  });
  it("routes unmodified Enter through the explicit image action", () => {
    const state = new PageState();
    state.image.imageMode = true;
    const generateImage = vi.spyOn(state.image, "generateImage").mockResolvedValue();
    const sendMessage = vi.spyOn(state, "sendMessage").mockResolvedValue(true);
    const event = {
      key: "Enter",
      shiftKey: false,
      preventDefault: vi.fn(),
    } as unknown as KeyboardEvent;

    state.handleComposerKeydown(event);

    expect(event.preventDefault).toHaveBeenCalledOnce();
    expect(generateImage).toHaveBeenCalledOnce();
    expect(sendMessage).not.toHaveBeenCalled();
  });

  it("skips Cloud credential validation before persisting a ready local request", async () => {
    const tauriRuntime = globalThis as typeof globalThis & { isTauri?: boolean };
    const previousIsTauri = tauriRuntime.isTauri;
    tauriRuntime.isTauri = true;

    try {
      const state = new PageState();
      state.image.imageMode = true;
      state.image.imageExecution = "local";
      state.image.localImageAvailability = {
        modelId: "Qwen/Qwen-Image-2512",
        packageId: "qwen-image-2512",
        runtimeId: "local-image-worker",
        license: "Apache-2.0",
        sourceRevision: "review-fixture",
        expectedDiskBytes: 1,
        workerExpectedDiskBytes: 1,
        requiredMemoryBytes: 1,
        availability: "ready",
      };
      state.prompt = "Draw Bottie locally";
      const persist = vi.spyOn(state.history, "persistUserMessage").mockResolvedValue(null);

      await state.image.generateImage();

      expect(persist).toHaveBeenCalledWith("Draw Bottie locally", []);
      expect(state.image.imageFeedback).toBe("The image prompt could not be saved.");
    } finally {
      if (previousIsTauri === undefined) Reflect.deleteProperty(tauriRuntime, "isTauri");
      else tauriRuntime.isTauri = previousIsTauri;
    }
  });

  it("persists ready attachment IDs and invokes hosted editing in visible order", async () => {
    const tauriRuntime = globalThis as typeof globalThis & { isTauri?: boolean };
    const previousIsTauri = tauriRuntime.isTauri;
    tauriRuntime.isTauri = true;
    imageInference.validateQwenImageConfiguration.mockResolvedValue({});
    imageInference.startImageEditing.mockResolvedValue({
      runId: "edit-run",
      message: pendingAssistantMessage("assistant-edit"),
    });

    try {
      const state = new PageState();
      state.image.imageMode = true;
      state.image.imageExecution = "cloud";
      state.image.imageSize = "landscape";
      state.image.imageCount = 2;
      state.prompt = "Make these images nocturnal";
      state.attachment.items = [readyImage("source-b"), readyImage("source-a")];
      const persist = vi.spyOn(state.history, "persistUserMessage").mockResolvedValue({
        conversationId: "conversation",
        requestMessageId: "request",
      });

      await state.image.generateImage();

      expect(persist).toHaveBeenCalledWith("Make these images nocturnal", ["source-b", "source-a"]);
      expect(imageInference.startImageEditing).toHaveBeenCalledWith(
        {
          conversationId: "conversation",
          requestMessageId: "request",
          prompt: "Make these images nocturnal",
          width: 2_496,
          height: 1_664,
          count: 2,
          sources: [
            { sourceType: "attachment", sourceId: "source-b" },
            { sourceType: "attachment", sourceId: "source-a" },
          ],
        },
        expect.any(Function),
      );
      expect(state.attachment.items).toEqual([]);
      expect(
        state.messages.find((message) => message.storageId === "request")?.attachments?.map(({ id }) => id),
      ).toEqual(["source-b", "source-a"]);
    } finally {
      imageInference.startImageEditing.mockReset();
      imageInference.validateQwenImageConfiguration.mockReset();
      if (previousIsTauri === undefined) Reflect.deleteProperty(tauriRuntime, "isTauri");
      else tauriRuntime.isTauri = previousIsTauri;
    }
  });

  it("invokes hosted editing with a selected completed ancestor without attaching it to the request", async () => {
    const tauriRuntime = globalThis as typeof globalThis & { isTauri?: boolean };
    const previousIsTauri = tauriRuntime.isTauri;
    tauriRuntime.isTauri = true;
    imageInference.validateQwenImageConfiguration.mockResolvedValue({});
    imageInference.startImageEditing.mockResolvedValue({
      runId: "edit-run",
      message: pendingAssistantMessage("assistant-edit"),
    });

    try {
      const state = new PageState();
      state.image.imageMode = true;
      state.image.imageExecution = "cloud";
      state.prompt = "Use the prior composition";
      state.attachment.items = [];
      state.messages = [completedGeneratedMessage("generated-source")];
      state.image.toggleGeneratedImageSource("generated-source");
      const persist = vi.spyOn(state.history, "persistUserMessage").mockResolvedValue({
        conversationId: "conversation",
        requestMessageId: "request",
      });

      await state.image.generateImage();

      expect(persist).toHaveBeenCalledWith("Use the prior composition", []);
      expect(imageInference.startImageEditing).toHaveBeenCalledWith(
        expect.objectContaining({
          sources: [{ sourceType: "generated_asset", sourceId: "generated-source" }],
        }),
        expect.any(Function),
      );
      expect(state.image.selectedGeneratedImageSources).toEqual([]);
    } finally {
      imageInference.startImageEditing.mockReset();
      imageInference.validateQwenImageConfiguration.mockReset();
      if (previousIsTauri === undefined) Reflect.deleteProperty(tauriRuntime, "isTauri");
      else tauriRuntime.isTauri = previousIsTauri;
    }
  });

  it("retains the complete edit draft when native source validation rejects the run", async () => {
    const tauriRuntime = globalThis as typeof globalThis & { isTauri?: boolean };
    const previousIsTauri = tauriRuntime.isTauri;
    tauriRuntime.isTauri = true;
    imageInference.validateQwenImageConfiguration.mockResolvedValue({});
    imageInference.startImageEditing.mockRejectedValue({
      code: "invalid_request",
      message: "The image editing source is invalid.",
      retryable: false,
    });

    try {
      const state = new PageState();
      state.image.imageMode = true;
      state.image.imageExecution = "cloud";
      state.prompt = "Keep this exact edit draft";
      state.attachment.items = [readyImage("attachment-source")];
      state.messages = [completedGeneratedMessage("generated-source")];
      state.image.toggleGeneratedImageSource("generated-source");
      vi.spyOn(state.history, "persistUserMessage").mockResolvedValue({
        conversationId: "conversation",
        requestMessageId: "request",
      });

      await state.image.generateImage();

      expect(state.prompt).toBe("Keep this exact edit draft");
      expect(state.attachment.items.map(({ id }) => id)).toEqual(["attachment-source"]);
      expect(state.image.selectedGeneratedImageSourceIds).toEqual(["generated-source"]);
      expect(state.isGenerating).toBe(false);
    } finally {
      imageInference.startImageEditing.mockReset();
      imageInference.validateQwenImageConfiguration.mockReset();
      if (previousIsTauri === undefined) Reflect.deleteProperty(tauriRuntime, "isTauri");
      else tauriRuntime.isTauri = previousIsTauri;
    }
  });
});

/** Builds one ready normalized image attachment without exposing native bytes or paths. */
function readyImage(id: string): import("#lib/presentation.ts").Attachment {
  return {
    id,
    name: `${id}.png`,
    size: "4 KB",
    kind: "image",
    mimeType: "image/png",
    previewUrl: null,
    extraction: {
      state: "unsupported",
      format: null,
      characterCount: null,
      pageCount: null,
      errorCode: null,
    },
    indexing: { state: "unsupported" },
    normalization: { state: "ready", format: "png", width: 64, height: 64, byteSize: 4_096, errorCode: null },
  };
}

/** Builds one pending assistant record returned by accepted native image commands. */
function pendingAssistantMessage(id: string): import("#lib/storage.ts").StoredMessage {
  return {
    id,
    role: "assistant",
    text: "",
    reasoning: null,
    state: "partial",
    providerId: "qwen-image",
    modelId: "qwen-image-2.0-2026-03-03",
    providerRun: null,
    rating: null,
    attachments: [],
    generatedAssets: [],
    createdAtMs: 1,
  };
}

/** Builds one visible completed generated image eligible for exact ancestry revalidation. */
function completedGeneratedMessage(assetId: string): import("#lib/presentation.ts").Message {
  return {
    id: 1,
    storageId: "prior-assistant",
    role: "assistant",
    content: "Generated image.",
    generatedAssets: [
      {
        id: assetId,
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
        sources: [],
        previewUrl: "bottie-generated-asset://generated-source",
      },
    ],
  };
}

describe("PageState voice barge-in", () => {
  it("requests generation cancellation before awaiting playback shutdown and capture", async () => {
    const state = new PageState();
    state.isGenerating = true;
    state.speech.status = {
      phase: "speaking",
      selectedVoiceId: "local-voice-001",
      errorCode: null,
      latency: { playbackAcceptedMs: 12, outputLatencyMs: null },
    };

    const order: string[] = [];
    const cancel = vi.spyOn(state, "stopGenerating").mockImplementation(() => {
      order.push("cancel");
    });
    let resolveStop = () => {};
    vi.spyOn(state.speech, "stop").mockImplementation(
      () =>
        new Promise<boolean>((resolve) => {
          order.push("stop_playback");
          resolveStop = () => resolve(true);
        }),
    );
    const capture = vi.spyOn(state.microphone, "start").mockImplementation(async () => {
      order.push("start_capture");
    });

    const bargeIn = state.startMicrophoneCapture();

    expect(cancel).toHaveBeenCalledOnce();
    expect(capture).not.toHaveBeenCalled();
    resolveStop();
    await bargeIn;

    expect(order).toEqual(["cancel", "stop_playback", "start_capture"]);
  });

  it("keeps capture fail-closed when local playback cannot be stopped", async () => {
    const state = new PageState();
    state.speech.status = {
      phase: "speaking",
      selectedVoiceId: "local-voice-001",
      errorCode: null,
      latency: { playbackAcceptedMs: 12, outputLatencyMs: null },
    };
    vi.spyOn(state.speech, "stop").mockResolvedValue(false);
    const capture = vi.spyOn(state.microphone, "start").mockResolvedValue();

    await state.startMicrophoneCapture();

    expect(capture).not.toHaveBeenCalled();
  });
});

describe("PageState captured-audio choices", () => {
  it("allows an incompatible route change to turn delivery back off", () => {
    const state = new PageState();
    state.microphone.status = { ...state.microphone.status, phase: "captured" };

    state.microphone.toggleSendAudio(true);
    expect(state.microphone.sendAudio).toBe(true);

    state.microphone.toggleSendAudio(false);
    expect(state.microphone.sendAudio).toBe(false);
    state.microphone.toggleSendAudio(false);
    expect(state.microphone.sendAudio).toBe(false);
  });
});

describe("PageState transcript text fallback", () => {
  it("keeps a copied transcript editable when no provider or model is available", () => {
    const state = new PageState();
    state.provider.providerStatus = "offline";
    state.provider.models = [];
    state.provider.selectedModelKey = "";
    state.microphone.status = {
      ...state.microphone.status,
      phase: "captured",
      transcriptionPhase: "ready",
      transcriptSegments: [{ text: "Offline draft", startMs: 0, endMs: 800, isFinal: true, isCorrected: false }],
    };

    expect(state.canSend).toBe(false);
    expect(state.canCompose).toBe(true);

    state.useMicrophoneTranscriptAsText();

    expect(state.prompt).toBe("Offline draft");
    expect(state.canCompose).toBe(true);
  });

  it("keeps an existing offline draft editable but does not open an empty unavailable composer", () => {
    const state = new PageState();
    state.provider.providerStatus = "offline";

    expect(state.canCompose).toBe(false);
    state.prompt = "Keep editing locally";
    expect(state.canCompose).toBe(true);
  });

  it("does not let an existing draft bypass the native persistence lock", () => {
    const state = new PageState();
    state.prompt = "Submission in progress";
    state.isPersistingMessage = true;

    expect(state.canCompose).toBe(false);
  });

  it("appends the current corrected transcript without consuming or submitting capture state", () => {
    const state = new PageState();
    state.prompt = "Existing draft";
    state.microphone.status = {
      ...state.microphone.status,
      phase: "captured",
      retainedByteSize: 48_000,
      transcriptionPhase: "ready",
      transcriptSegments: [
        { text: "First turn", startMs: 0, endMs: 800, isFinal: true, isCorrected: false },
        { text: "Corrected turn", startMs: 900, endMs: 1_600, isFinal: true, isCorrected: true },
      ],
    };
    const retainedStatus = state.microphone.status;
    const focus = vi.spyOn(state.interaction, "focusDraftAfterUpdate").mockResolvedValue();

    state.useMicrophoneTranscriptAsText();

    expect(state.prompt).toBe("Existing draft\n\nFirst turn\nCorrected turn");
    expect(state.microphone.status).toBe(retainedStatus);
    expect(state.microphone.status.retainedByteSize).toBe(48_000);
    expect(state.microphoneTranscriptDraftFeedback).toBe(
      "Transcript appended to the editable draft. Nothing was sent.",
    );
    expect(state.microphoneTranscriptDraftError).toBe(false);
    expect(focus).toHaveBeenCalledOnce();
  });

  it("fails visibly without changing an over-limit draft or retained capture", () => {
    const state = new PageState();
    state.prompt = "é".repeat(MAX_COMPOSER_DRAFT_BYTES / 2);
    state.microphone.status = {
      ...state.microphone.status,
      phase: "captured",
      retainedByteSize: 48_000,
      transcriptionPhase: "ready",
      transcriptSegments: [{ text: "One more turn", startMs: 0, endMs: 800, isFinal: true, isCorrected: false }],
    };
    const originalDraft = state.prompt;
    const retainedStatus = state.microphone.status;

    state.useMicrophoneTranscriptAsText();

    expect(state.prompt).toBe(originalDraft);
    expect(state.microphone.status).toBe(retainedStatus);
    expect(state.microphoneTranscriptDraftError).toBe(true);
    expect(state.microphoneTranscriptDraftFeedback).toContain("combined draft exceeds the 32 KiB text limit");
  });
});

describe("PageState new chat", () => {
  it("retires the old run before awaiting speech shutdown", async () => {
    const state = new PageState();
    state.run.generation = 4;
    state.isGenerating = true;
    state.messages = [{ id: 1, role: "user", text: "old" } as never];
    state.speech.status = {
      phase: "speaking",
      selectedVoiceId: "local-voice-001",
      errorCode: null,
      latency: { playbackAcceptedMs: 12, outputLatencyMs: null },
    };
    let resolveStop = () => {};
    vi.spyOn(state.speech, "stop").mockImplementation(
      () => new Promise<boolean>((resolve) => (resolveStop = () => resolve(true))),
    );
    vi.spyOn(state.history, "startNew").mockResolvedValue(undefined as never);

    const started = state.startNewChat();

    expect(state.run.generation).toBe(5);
    expect(state.isGenerating).toBe(false);
    expect(state.messages).toEqual([]);
    resolveStop();
    await started;
  });
});

describe("PageState backup restore", () => {
  const stale = [{ id: 1, role: "user", content: "From before the restore" }] satisfies PageState["messages"];
  const restored = [{ id: 2, role: "user", content: "From the backup" }] satisfies PageState["messages"];

  it("shows the restored conversation after a successful restore", async () => {
    const state = new PageState();
    state.messages = stale;
    vi.spyOn(state.history.backups, "restoreBackup").mockResolvedValue(restored);

    await state.restoreBackup();

    expect(state.messages).toEqual(restored);
  });

  it("clears the pre-restore view when reloading the restored data fails (#260)", async () => {
    const state = new PageState();
    state.messages = stale;
    vi.spyOn(state.history.backups, "restoreBackup").mockImplementation(async () => {
      state.history.backups.restoreReloadFailed = true;
      return null;
    });

    await state.restoreBackup();

    expect(state.messages).toEqual([]);
  });

  it("keeps the current view when the restore is cancelled or fails before replacing data", async () => {
    const state = new PageState();
    state.messages = stale;
    vi.spyOn(state.history.backups, "restoreBackup").mockResolvedValue(null);
    const recheck = vi.spyOn(state.recovery, "recheckAfterFailedRestore").mockResolvedValue();

    await state.restoreBackup();

    expect(state.messages).toEqual(stale);
    expect(recheck).not.toHaveBeenCalled();
  });

  it("re-checks recovery status after a failed restore, so a paused store shows the recovery screen (#274)", async () => {
    const state = new PageState();
    vi.spyOn(state.history.backups, "restoreBackup").mockImplementation(async () => {
      state.history.backups.backupFailed = true;
      return null;
    });
    const recheck = vi.spyOn(state.recovery, "recheckAfterFailedRestore").mockResolvedValue();

    await state.restoreBackup();

    expect(recheck).toHaveBeenCalledExactlyOnceWith(state.history);
  });
});

describe("PageState.initialize", () => {
  it("stops before loading conversations when the recovery status blocks startup (#284)", async () => {
    const runtime = globalThis as typeof globalThis & { isTauri?: boolean };
    const original = runtime.isTauri;
    runtime.isTauri = true;
    vi.spyOn(console, "warn").mockImplementation(() => {});
    try {
      const state = new PageState();
      vi.spyOn(state.attachment, "listenForProcessingUpdates").mockResolvedValue();
      vi.spyOn(state.kastellan, "listen").mockResolvedValue();
      vi.spyOn(state.localImageAcquisition, "initialize").mockResolvedValue();
      vi.spyOn(state.recovery, "initialize").mockResolvedValue(false);
      const history = vi.spyOn(state.history, "initialize");

      await state.initialize();

      expect(history).not.toHaveBeenCalled();
      expect(state.provider.providerStatus).toBe("offline");
    } finally {
      if (original === undefined) Reflect.deleteProperty(runtime, "isTauri");
      else runtime.isTauri = original;
    }
  });
});

describe("PageState.shortcutsBlocked", () => {
  it("blocks app shortcuts while the storage status is unread, failed or paused (#288)", () => {
    const state = new PageState();
    vi.spyOn(state.firstRun, "requiresSetup").mockReturnValue(false);
    const status = {
      automaticBackupCount: 0,
      latestAutomaticBackupAtMs: null,
      interruptedRestoreCopyUnavailable: false,
    };

    state.recovery.status = null;
    expect(state.shortcutsBlocked).toBe(true);
    state.recovery.status = { ...status, state: "recovery_required" };
    expect(state.shortcutsBlocked).toBe(true);
    state.recovery.status = { ...status, state: "ready" };
    expect(state.shortcutsBlocked).toBe(false);
  });
});
