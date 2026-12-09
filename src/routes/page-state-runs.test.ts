import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const inference = vi.hoisted(() => ({
  startChat: vi.fn(),
  cancelChat: vi.fn(),
  cancelImageGeneration: vi.fn(),
}));

vi.mock("$lib/inference", async (importOriginal) => ({
  ...(await importOriginal<typeof import("$lib/inference")>()),
  startChat: inference.startChat,
  cancelChat: inference.cancelChat,
  cancelImageGeneration: inference.cancelImageGeneration,
}));
vi.mock("$lib/microphone", async (importOriginal) => ({
  ...(await importOriginal<typeof import("$lib/microphone")>()),
  getMicrophoneStatus: vi.fn().mockRejectedValue(new Error("no microphone in tests")),
}));

import { modelKey } from "$lib/chat";
import type { ModelInfo, StreamEvent } from "$lib/inference";
import type { LocalImageAcquisitionStatus } from "$lib/local-image";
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
