import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const inference = vi.hoisted(() => ({
  startChat: vi.fn(),
  cancelChat: vi.fn(),
  cancelImageGeneration: vi.fn(),
  startImageGeneration: vi.fn(),
  retryImageGeneration: vi.fn(),
  validateQwenImageConfiguration: vi.fn(),
}));

vi.mock("#lib/inference.ts", async (importOriginal) => ({
  ...(await importOriginal<typeof import("#lib/inference.ts")>()),
  ...inference,
}));
vi.mock("#lib/microphone.ts", async (importOriginal) => ({
  ...(await importOriginal<typeof import("#lib/microphone.ts")>()),
  getMicrophoneStatus: vi.fn().mockRejectedValue(new Error("no microphone in tests")),
}));

import { modelKey } from "#lib/chat.ts";
import type { ImageGenerationEvent, ModelInfo, StreamEvent } from "#lib/inference.ts";
import type { LocalImageAcquisitionStatus } from "#lib/local-image.ts";
import type { GeneratedAsset } from "#lib/presentation.ts";
import { PageState } from "./page-state.svelte";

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

const runtime = globalThis as typeof globalThis & { isTauri?: boolean };
const originalIsTauri = runtime.isTauri;

/** Wiring between PageState and the run, chat-run and provider modules split out in #261. */
describe("PageState run wiring", () => {
  let onEvent: ((event: StreamEvent) => void) | null;

  beforeEach(() => {
    vi.clearAllMocks();
    runtime.isTauri = true;
    onEvent = null;
    inference.startChat.mockImplementation(async (_request, _context, handler: (event: StreamEvent) => void) => {
      onEvent = handler;
      return { runId: "chat-run" };
    });
    inference.cancelChat.mockResolvedValue(undefined);
    inference.cancelImageGeneration.mockResolvedValue(undefined);
  });

  afterEach(() => {
    vi.restoreAllMocks(); // console.warn is spied on per test
    if (originalIsTauri === undefined) Reflect.deleteProperty(runtime, "isTauri");
    else runtime.isTauri = originalIsTauri;
  });

  /** Builds a page that can answer with a local model; saving and reloading history are stubbed. */
  function readyPage(): PageState {
    const state = new PageState();
    state.provider.providerStatus = "available";
    state.provider.models = [LOCAL_MODEL];
    state.provider.selectedModelKey = modelKey(LOCAL_MODEL);
    vi.spyOn(state.history, "persistUserMessage").mockResolvedValue({
      conversationId: "conversation",
      requestMessageId: "request",
    });
    vi.spyOn(state.history, "refreshAfterGeneration").mockResolvedValue(null);
    vi.spyOn(state.history, "startNew").mockResolvedValue();
    return state;
  }

  /** Sends one chat prompt and waits until the native run has been accepted. */
  async function sendChat(state: PageState): Promise<(event: StreamEvent) => void> {
    state.prompt = "Hello";
    expect(await state.sendMessage()).toBe(true);
    await vi.waitFor(() => expect(state.run.activeRunId).toBe("chat-run"));
    return onEvent!;
  }

  it("streams chat events into the reply and finishes the run on completion", async () => {
    const state = readyPage();
    const emit = await sendChat(state);

    emit({ type: "started", runId: "chat-run", providerId: "ollama", modelId: "gemma3:4b" });
    emit({ type: "text_delta", runId: "chat-run", delta: "Hi " });
    emit({ type: "text_delta", runId: "chat-run", delta: "there" });
    expect(state.messages.at(-1)?.content).toBe("Hi there");
    expect(state.isGenerating).toBe(true);

    emit({ type: "completed", runId: "chat-run", usage: null });
    await vi.waitFor(() => expect(state.isGenerating).toBe(false));
    expect(state.run.activeRunId).toBeNull();
    state.dispose();
  });

  it("drops a late event from a run retired by New chat", async () => {
    const state = readyPage();
    const emit = await sendChat(state);

    await state.startNewChat();
    emit({ type: "text_delta", runId: "chat-run", delta: "late" });

    expect(inference.cancelChat).toHaveBeenCalledWith("chat-run");
    expect(state.messages).toEqual([]);
    expect(state.isGenerating).toBe(false);
    state.dispose();
  });

  it("stops a chat run through the chat cancel command", async () => {
    const state = readyPage();
    await sendChat(state);

    state.stopGenerating();

    expect(inference.cancelChat).toHaveBeenCalledWith("chat-run");
    expect(inference.cancelImageGeneration).not.toHaveBeenCalled();
    await new Promise((resolve) => setTimeout(resolve, 0)); // let the accepted cancel settle
    expect(state.messages.at(-1)?.meta).toBe("Stopping · saving partial response");
    state.dispose();
  });

  it("stops an image run through the image cancel command", () => {
    const state = readyPage();
    state.run.begin("image");
    state.run.activeRunId = "image-run";

    state.stopGenerating();

    expect(inference.cancelImageGeneration).toHaveBeenCalledWith("image-run");
    expect(inference.cancelChat).not.toHaveBeenCalled();
    state.dispose();
  });

  it("lets Stop be pressed again after a rejected chat cancel (#294)", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    const state = readyPage();
    await sendChat(state);
    inference.cancelChat.mockRejectedValueOnce(new Error("native cancel failed"));

    state.stopGenerating();
    await vi.waitFor(() => expect(state.run.cancellationRequested).toBe(false));

    expect(state.messages.at(-1)?.meta).toBe("Could not stop · press Stop to try again");
    expect(warn).toHaveBeenCalled();
    state.stopGenerating();
    expect(inference.cancelChat).toHaveBeenCalledTimes(2);
    state.dispose();
  });

  it("lets Stop be pressed again after a rejected image cancel (#294)", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => {});
    const state = readyPage();
    const run = state.run.begin("image");
    state.run.activeRunId = "image-run";
    inference.cancelImageGeneration.mockRejectedValueOnce(new Error("native cancel failed"));

    state.stopGenerating();
    await vi.waitFor(() => expect(state.run.cancellationRequested).toBe(false));

    expect(state.run.isCurrent(run)).toBe(true);
    expect(state.image.imageFeedback).toBe("Could not stop · press Stop to try again");
    state.stopGenerating();
    expect(inference.cancelImageGeneration).toHaveBeenCalledTimes(2);
    state.dispose();
  });

  it("keeps streaming, not failed, when the deferred stop-time cancel is rejected (#294)", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => {});
    let accept: (run: { runId: string }) => void = () => {};
    inference.startChat.mockImplementation(() => new Promise<{ runId: string }>((resolve) => (accept = resolve)));
    inference.cancelChat.mockRejectedValueOnce(new Error("native cancel failed"));
    const state = readyPage();
    state.prompt = "Hello";
    const sent = state.sendMessage(); // resolves only once the native run is accepted
    await vi.waitFor(() => expect(inference.startChat).toHaveBeenCalled());

    state.stopGenerating(); // before the native run id is known, so the cancel is deferred
    accept({ runId: "chat-run" });
    expect(await sent).toBe(true);
    expect(inference.cancelChat).toHaveBeenCalledWith("chat-run");
    await vi.waitFor(() => expect(state.run.cancellationRequested).toBe(false));

    expect(state.isGenerating).toBe(true);
    expect(state.messages.at(-1)?.error).toBeFalsy();
    expect(state.provider.providerError).toBeNull();
    state.dispose();
  });

  it("logs a rejected cancel for a run New chat retired before it was accepted (#294)", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    let accept: (run: { runId: string }) => void = () => {};
    inference.startChat.mockImplementation(() => new Promise<{ runId: string }>((resolve) => (accept = resolve)));
    inference.cancelChat.mockRejectedValueOnce(new Error("native cancel failed"));
    const state = readyPage();
    state.prompt = "Hello";
    const sent = state.sendMessage(); // resolves only once the native run is accepted
    await vi.waitFor(() => expect(inference.startChat).toHaveBeenCalled());

    await state.startNewChat();
    accept({ runId: "chat-run" });
    expect(await sent).toBe(true);

    await vi.waitFor(() => expect(warn).toHaveBeenCalledWith("Could not cancel the chat run", expect.any(Error)));
    state.dispose();
  });

  it("logs a rejected cancel when New chat retires a running chat (#294)", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    const state = readyPage();
    await sendChat(state);
    inference.cancelChat.mockRejectedValueOnce(new Error("native cancel failed"));

    await state.startNewChat();

    await vi.waitFor(() => expect(warn).toHaveBeenCalledWith("Could not cancel the chat run", expect.any(Error)));
    expect(state.isGenerating).toBe(false);
    expect(state.messages).toEqual([]);
    state.dispose();
  });

  /** Starts a new or retried image run whose native accept waits until the returned `accept` is called. */
  async function startHeldImageRun(state: PageState, start: "generate" | "retry"): Promise<() => Promise<void>> {
    let resolve: () => void = () => {};
    const native = start === "generate" ? inference.startImageGeneration : inference.retryImageGeneration;
    native.mockImplementation(
      () => new Promise((done) => (resolve = () => done({ runId: "image-run", message: imageResponse() }))),
    );
    let finished: Promise<void>;
    if (start === "generate") {
      state.image.imageMode = true;
      state.image.imageExecution = "cloud";
      state.prompt = "A blue robot";
      finished = state.image.generateImage();
    } else {
      state.messages.push(failedImageReply());
      finished = state.image.retryGeneratedImage(FAILED_IMAGE_REPLY_ID);
    }
    await vi.waitFor(() => expect(native).toHaveBeenCalled());
    return async () => {
      resolve();
      await finished;
    };
  }

  for (const start of ["generate", "retry"] as const) {
    it(`keeps a ${start} image run going when its deferred stop-time cancel is rejected (#294)`, async () => {
      vi.spyOn(console, "warn").mockImplementation(() => {});
      inference.cancelImageGeneration.mockRejectedValueOnce(new Error("native cancel failed"));
      const state = readyPage();
      const accept = await startHeldImageRun(state, start);

      state.stopGenerating(); // before the native run id is known, so the cancel is deferred
      await accept();

      expect(inference.cancelImageGeneration).toHaveBeenCalledWith("image-run");
      expect(state.isGenerating).toBe(true);
      expect(state.provider.providerError).toBeNull();
      expect(state.run.cancellationRequested).toBe(false);
      expect(state.image.imageFeedback).toBe("Could not stop · press Stop to try again");
      state.dispose();
    });

    it(`logs a rejected cancel for a ${start} image run New chat retired before it was accepted (#294)`, async () => {
      const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
      inference.cancelImageGeneration.mockRejectedValueOnce(new Error("native cancel failed"));
      const state = readyPage();
      const accept = await startHeldImageRun(state, start);

      await state.startNewChat();
      await accept();

      expect(inference.cancelImageGeneration).toHaveBeenCalledWith("image-run");
      expect(warn).toHaveBeenCalledWith("Could not cancel the image run", expect.any(Error));
      state.dispose();
    });
  }

  /** Holds the history refresh that follows a terminal event, so the run stays finalizing until `release`. */
  function holdRefresh(state: PageState): () => void {
    let release: () => void = () => {};
    vi.spyOn(state.history, "refreshAfterGeneration").mockReturnValue(
      new Promise((resolve) => (release = () => resolve(null))),
    );
    return release;
  }

  /** Makes the next `cancel` call stay in flight until the returned function rejects it. */
  function holdCancel(cancel: typeof inference.cancelChat): () => void {
    let reject: (error: Error) => void = () => {};
    cancel.mockImplementationOnce(() => new Promise((_, fail) => (reject = fail)));
    return () => reject(new Error("native cancel failed"));
  }

  const CHAT_ENDINGS: StreamEvent[] = [
    { type: "completed", runId: "chat-run", usage: null },
    { type: "cancelled", runId: "chat-run" },
  ];
  for (const ending of CHAT_ENDINGS) {
    it(`keeps a ${ending.type} reply's final text when an in-flight cancel is rejected (#296)`, async () => {
      const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
      const state = readyPage();
      const emit = await sendChat(state);
      const releaseRefresh = holdRefresh(state);
      const rejectCancel = holdCancel(inference.cancelChat);

      state.stopGenerating(); // the cancel is now in flight
      emit(ending); // but the run ended first
      const finalText = state.messages.at(-1)?.meta;
      expect(finalText).not.toBe("Stopping · saving partial response");
      rejectCancel();
      await vi.waitFor(() => expect(warn).toHaveBeenCalledWith("Could not cancel the chat run", expect.any(Error)));
      await new Promise((resolve) => setTimeout(resolve, 0)); // let sendStop continue past the rejected cancel

      expect(state.messages.at(-1)?.meta).toBe(finalText);
      releaseRefresh();
      await vi.waitFor(() => expect(state.isGenerating).toBe(false));
      expect(state.messages.at(-1)?.meta).toBe(finalText);
      state.dispose();
    });
  }

  const IMAGE_FAILURE = { code: "server", message: "The image provider failed.", retryable: true } as const;
  const IMAGE_ENDINGS: [ImageGenerationEvent, string][] = [
    [
      { type: "completed", runId: "image-run", message: imageResponse() },
      "Generated PNG bytes are stored privately on this device.",
    ],
    [{ type: "failed", runId: "image-run", message: null, error: IMAGE_FAILURE }, IMAGE_FAILURE.message],
  ];
  for (const [ending, finalText] of IMAGE_ENDINGS) {
    it(`keeps a ${ending.type} image run's feedback when an in-flight cancel is rejected (#296)`, async () => {
      const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
      let emit: (event: ImageGenerationEvent) => void = () => {};
      inference.retryImageGeneration.mockImplementation(async (_request, handler: typeof emit) => {
        emit = handler;
        return { runId: "image-run", message: imageResponse() };
      });
      const state = readyPage();
      state.messages.push(failedImageReply());
      await state.image.retryGeneratedImage(FAILED_IMAGE_REPLY_ID);
      const releaseRefresh = holdRefresh(state);
      const rejectCancel = holdCancel(inference.cancelImageGeneration);

      state.stopGenerating(); // the cancel is now in flight
      emit(ending); // but the run ended first
      expect(state.image.imageFeedback).toBe(finalText);
      rejectCancel();
      await vi.waitFor(() => expect(warn).toHaveBeenCalledWith("Could not cancel the image run", expect.any(Error)));
      await new Promise((resolve) => setTimeout(resolve, 0)); // let sendStop continue past the rejected cancel

      expect(state.image.imageFeedback).toBe(finalText);
      releaseRefresh();
      await vi.waitFor(() => expect(state.isGenerating).toBe(false));
      state.dispose();
    });
  }

  it("ignores Stop once the run's terminal event has arrived (#296)", async () => {
    const state = readyPage();
    const emit = await sendChat(state);
    const releaseRefresh = holdRefresh(state);

    emit({ type: "completed", runId: "chat-run", usage: null });
    const completionText = state.messages.at(-1)?.meta;
    state.stopGenerating(); // Stop is still on screen until the history refresh returns

    expect(inference.cancelChat).not.toHaveBeenCalled();
    expect(state.run.cancellationRequested).toBe(false);
    expect(state.messages.at(-1)?.meta).toBe(completionText);
    releaseRefresh();
    await vi.waitFor(() => expect(state.isGenerating).toBe(false));
    state.dispose();
  });

  it("stops the run that follows a finished one (#296)", async () => {
    const state = readyPage();
    const emit = await sendChat(state);
    emit({ type: "completed", runId: "chat-run", usage: null });
    await vi.waitFor(() => expect(state.isGenerating).toBe(false));

    await sendChat(state);
    state.stopGenerating();

    expect(inference.cancelChat).toHaveBeenCalledWith("chat-run");
    expect(state.messages.at(-1)?.meta).toBe("Stopping · saving partial response");
    state.dispose();
  });

  // `readyPage` stubs the history refresh to return nothing, so the reply shown is the one the run handlers wrote.
  it("drops the Stop text from a reply whose run then fails (#298)", async () => {
    const state = readyPage();
    const emit = await sendChat(state);

    state.stopGenerating();
    expect(state.messages.at(-1)?.meta).toBe("Stopping · saving partial response");
    emit({ type: "failed", runId: "chat-run", error: { code: "server", message: "boom", retryable: true } });
    await vi.waitFor(() => expect(state.isGenerating).toBe(false));

    expect(state.messages.at(-1)).toMatchObject({ content: "boom", error: true });
    expect(state.messages.at(-1)?.meta).toBeUndefined();
    state.dispose();
  });

  it("drops the Stop text from a reply whose start is rejected after Stop (#298)", async () => {
    let refuse: (error: Error) => void = () => {};
    inference.startChat.mockImplementation(() => new Promise<{ runId: string }>((_, reject) => (refuse = reject)));
    const state = readyPage();
    state.prompt = "Hello";
    const sent = state.sendMessage(); // settles only once the native start is answered
    await vi.waitFor(() => expect(inference.startChat).toHaveBeenCalled());

    state.stopGenerating(); // before the native run id is known
    expect(state.messages.at(-1)?.meta).toBe("Stopping · saving partial response");
    refuse(new Error("start refused"));
    await sent;
    await vi.waitFor(() => expect(state.isGenerating).toBe(false));

    expect(state.messages.at(-1)?.error).toBe(true);
    expect(state.messages.at(-1)?.meta).toBeUndefined();
    state.dispose();
  });

  it("turns off memory, web and email tools when the provider changes", async () => {
    runtime.isTauri = false; // skip model discovery; only the synchronous reset is under test
    const state = readyPage();
    state.memory.enabled = true;
    state.web.enabled = true;
    state.email.enabled = true;

    await state.provider.changeProvider("anthropic");

    expect(state.memory.enabled).toBe(false);
    expect(state.web.enabled).toBe(false);
    expect(state.email.enabled).toBe(false);
    expect(state.provider.selectedProviderId).toBe("anthropic");
    expect(state.provider.models).toEqual([]);
    state.dispose();
  });

  it("hands local-image readiness from startup to the Image tab", async () => {
    const state = readyPage();
    vi.spyOn(state.attachment, "listenForProcessingUpdates").mockResolvedValue();
    vi.spyOn(state.kastellan, "listen").mockResolvedValue();
    vi.spyOn(state.recovery, "initialize").mockResolvedValue(false);
    let onStatus: ((status: LocalImageAcquisitionStatus) => void) | null = null;
    vi.spyOn(state.localImageAcquisition, "initialize").mockImplementation(async (handler) => {
      onStatus = handler;
    });

    await state.initialize();
    onStatus!({
      modelId: "Qwen/Qwen-Image-2512",
      packageId: "AbstractFramework/qwen-image-2512-4bit",
      runtimeId: "mlx-gen@fca64a283737c68b67a7bfd88d93f7aa9101a95c",
      license: "Apache-2.0",
      sourceRevision: "423f1f5bf708c6e11eb78881ef9738422cea0814",
      expectedDiskBytes: 17_442_350_812,
      workerExpectedDiskBytes: 1_107_880_778,
      requiredMemoryBytes: 29_526_129_448,
      availability: "ready",
      phase: "ready",
      failure: null,
      downloadedFiles: 18,
      totalFiles: 18,
      downloadedBytes: 17_442_350_812,
      verifiedFiles: 18,
    });

    expect(state.image.localImageAvailability?.availability).toBe("ready");
    state.dispose();
  });
});

const FAILED_IMAGE_REPLY_ID = 7;

/** One visible failed cloud image reply that Retry may restart from its durable request. */
function failedImageReply(): import("#lib/presentation.ts").Message {
  return {
    id: FAILED_IMAGE_REPLY_ID,
    storageId: "failed-image-reply",
    role: "assistant",
    content: "",
    generatedAssets: [{ status: "failed", execution: "cloud", sources: [] } as unknown as GeneratedAsset],
  };
}

/** The pending assistant record a native image command returns once it accepts a run. */
function imageResponse(): import("#lib/storage.ts").StoredMessage {
  return {
    id: "image-response",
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
