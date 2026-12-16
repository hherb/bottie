import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const inference = vi.hoisted(() => ({ startChat: vi.fn() }));

vi.mock("$lib/inference", async (importOriginal) => ({
  ...(await importOriginal<typeof import("$lib/inference")>()),
  startChat: inference.startChat,
}));
vi.mock("$lib/microphone", async (importOriginal) => ({
  ...(await importOriginal<typeof import("$lib/microphone")>()),
  getMicrophoneStatus: vi.fn(),
  correctMicrophoneTranscript: vi.fn(),
}));
vi.mock("$lib/voice-conversation", async (importOriginal) => ({
  ...(await importOriginal<typeof import("$lib/voice-conversation")>()),
  startVoiceConversation: vi.fn(),
  resumeVoiceListening: vi.fn(),
  armVoiceReply: vi.fn(),
  interruptVoiceTurn: vi.fn(),
  endVoiceConversation: vi.fn(),
  getVoiceConversationStatus: vi.fn(),
}));

import { modelKey } from "$lib/chat";
import { correctMicrophoneTranscript, getMicrophoneStatus, type MicrophoneStatus } from "$lib/microphone";
import {
  armVoiceReply,
  endVoiceConversation,
  getVoiceConversationStatus,
  resumeVoiceListening,
  startVoiceConversation,
  type VoiceConversationStatus,
} from "$lib/voice-conversation";
import { PageState } from "./page-state.svelte";
import {
  CAPTURED_TRANSCRIPT,
  FINALIZING,
  IDLE_MICROPHONE,
  INACTIVE,
  LISTENING,
  LOCAL_MODEL,
  RECORDING_MICROPHONE,
  status,
  THINKING,
  TRANSCRIPT,
} from "./page-state-voice.fixtures";

const runtime = globalThis as typeof globalThis & { isTauri?: boolean };
const originalIsTauri = runtime.isTauri;

describe("PageState voice conversation turns", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    runtime.isTauri = true;
    inference.startChat.mockResolvedValue({ runId: "voice-run" });
    vi.mocked(getMicrophoneStatus).mockResolvedValue({ ...RECORDING_MICROPHONE });
    vi.mocked(startVoiceConversation).mockResolvedValue(LISTENING);
    vi.mocked(getVoiceConversationStatus).mockResolvedValue(LISTENING);
    vi.mocked(armVoiceReply).mockResolvedValue(THINKING);
    vi.mocked(resumeVoiceListening).mockResolvedValue(LISTENING);
    vi.mocked(endVoiceConversation).mockResolvedValue(INACTIVE);
    vi.mocked(correctMicrophoneTranscript).mockResolvedValue({ ...CAPTURED_TRANSCRIPT });
  });

  /** Every page a test built, disposed in `afterEach` so a failing test cannot leak its poll into the next one. */
  const pages: PageState[] = [];

  afterEach(() => {
    for (const page of pages.splice(0)) page.dispose();
    if (originalIsTauri === undefined) Reflect.deleteProperty(runtime, "isTauri");
    else runtime.isTauri = originalIsTauri;
  });

  /** Builds a page whose selected local model can answer, with native voice wrappers mocked. */
  function readyPage(): PageState {
    const state = new PageState();
    state.provider.providerStatus = "available";
    state.provider.models = [LOCAL_MODEL];
    state.provider.selectedModelKey = modelKey(LOCAL_MODEL);
    state.microphone.status = { ...IDLE_MICROPHONE };
    pages.push(state);
    return state;
  }

  /** Starts a conversation, then reports `microphone`: one finished capture with a transcript unless given. */
  async function captureOneTurn(state: PageState, microphone = CAPTURED_TRANSCRIPT): Promise<void> {
    await state.voiceTurn.start();
    vi.mocked(getMicrophoneStatus).mockResolvedValue({ ...microphone });
    await state.voice.refresh();
  }

  it("starts one conversation over the selected input", async () => {
    vi.mocked(startVoiceConversation).mockResolvedValue(LISTENING);
    const state = readyPage();

    await state.voiceTurn.start();

    expect(startVoiceConversation).toHaveBeenCalledOnce();
    expect(state.voice.status.active).toBe(true);
    expect(state.voice.status.phase).toBe("listening");
  });

  it("submits a finished capture through the ordinary send path exactly once", async () => {
    const state = readyPage();
    const persist = vi
      .spyOn(state.history, "persistUserMessage")
      .mockResolvedValue({ conversationId: "conversation", requestMessageId: "request" });

    await captureOneTurn(state);

    await vi.waitFor(() => expect(armVoiceReply).toHaveBeenCalledOnce());
    await vi.waitFor(() => expect(persist).toHaveBeenCalledOnce());
    expect(persist).toHaveBeenCalledWith(TRANSCRIPT, []);
    await vi.waitFor(() => expect(inference.startChat).toHaveBeenCalledOnce());
    expect(state.prompt).toBe("");
    expect(state.isGenerating).toBe(true);

    // A later status for the same submitted turn must never submit a second time.
    state.isGenerating = false;
    await state.voice.refresh();
    await vi.waitFor(() => expect(resumeVoiceListening).toHaveBeenCalledOnce());
    expect(armVoiceReply).toHaveBeenCalledOnce();
    expect(persist).toHaveBeenCalledOnce();
  });

  it("never sends a turn whose session the user ended while its reply was being armed", async () => {
    let finishArm!: (next: VoiceConversationStatus) => void;
    vi.mocked(armVoiceReply).mockReturnValue(new Promise((resolve) => (finishArm = resolve)));
    const state = readyPage();
    const persist = vi.spyOn(state.history, "persistUserMessage");

    await captureOneTurn(state);
    await vi.waitFor(() => expect(armVoiceReply).toHaveBeenCalledOnce());

    const ending = state.voiceTurn.end();
    finishArm(THINKING);
    await ending;

    expect(endVoiceConversation).toHaveBeenCalledOnce();
    expect(state.voice.status.active).toBe(false);
    expect(persist).not.toHaveBeenCalled();
    expect(inference.startChat).not.toHaveBeenCalled();
  });

  it("reopens listening once when a turn closed with nothing heard", async () => {
    const state = readyPage();

    await captureOneTurn(state, { ...CAPTURED_TRANSCRIPT, transcriptSegments: [] });

    await vi.waitFor(() => expect(resumeVoiceListening).toHaveBeenCalledOnce());
    expect(armVoiceReply).not.toHaveBeenCalled();
    // The same settled capture must not reopen twice before native input starts again.
    await state.voice.refresh();
    expect(resumeVoiceListening).toHaveBeenCalledOnce();
    expect(state.voice.status.active).toBe(true);
  });

  it("ends a session whose microphone failed and says why", async () => {
    const state = readyPage();

    await captureOneTurn(state, {
      ...IDLE_MICROPHONE,
      phase: "error",
      permission: "denied",
      errorCode: "permission_denied",
    });

    await vi.waitFor(() => expect(endVoiceConversation).toHaveBeenCalledOnce());
    expect(resumeVoiceListening).not.toHaveBeenCalled();
    expect(state.voiceTurn.feedback).toBe(
      "Microphone access was denied. Allow Bottie in system privacy settings, then try again.",
    );
  });

  it("ends a session whose recognition failed, instead of reopening as if nothing was heard", async () => {
    const state = readyPage();

    await captureOneTurn(state, {
      ...CAPTURED_TRANSCRIPT,
      transcriptSegments: [],
      transcriptionPhase: "error",
      transcriptionErrorCode: "model_unavailable",
    });

    await vi.waitFor(() => expect(state.voice.status.active).toBe(false));
    expect(resumeVoiceListening).not.toHaveBeenCalled();
    expect(state.voiceTurn.feedback).toBe(
      "The local speech model is unavailable. Check your connection, then record again.",
    );
  });

  it("never claims a copy into a draft that had no room for the turn", async () => {
    const state = readyPage();
    const draft = "a".repeat(32 * 1_024 - 10);
    state.prompt = draft;

    await captureOneTurn(state);

    await vi.waitFor(() => expect(state.voice.status.active).toBe(false));
    expect(state.prompt).toBe(draft);
    expect(state.voiceTurn.feedback).toBe("Finish or clear your draft first");
    expect(state.microphoneTranscriptDraftFeedback).toContain("was not added");
  });

  it("shows why a conversation was refused", async () => {
    const state = readyPage();
    vi.mocked(startVoiceConversation).mockRejectedValue("speech_unavailable");

    await state.voiceTurn.start();

    expect(state.voice.status.active).toBe(false);
    expect(state.voice.error).toBe("Local speech is unavailable, so the spoken reply cannot start.");
  });

  it("keeps the transcript and ends the session when no model can answer", async () => {
    vi.mocked(startVoiceConversation).mockResolvedValue(LISTENING);
    vi.mocked(endVoiceConversation).mockResolvedValue(INACTIVE);
    const state = new PageState();
    state.microphone.status = { ...IDLE_MICROPHONE };

    await captureOneTurn(state);

    await vi.waitFor(() => expect(endVoiceConversation).toHaveBeenCalledOnce());
    expect(armVoiceReply).not.toHaveBeenCalled();
    expect(state.prompt).toContain(TRANSCRIPT);
    expect(state.voiceTurn.feedback).toBe(
      "A voice turn needs a reachable provider and a selected model. The transcript stays in your draft.",
    );
  });

  it("keeps the transcript once and ends when the ordinary send path fails", async () => {
    const state = readyPage();
    vi.spyOn(state.history, "persistUserMessage").mockResolvedValue(null);

    await captureOneTurn(state);

    await vi.waitFor(() => expect(endVoiceConversation).toHaveBeenCalledOnce());
    expect(armVoiceReply).toHaveBeenCalledOnce();
    expect(state.prompt).toBe(TRANSCRIPT);
    expect(state.voiceTurn.feedback).toBe("The voice turn was not sent. The transcript stays in your draft.");
  });

  it("does not submit while a generation is still running", async () => {
    vi.mocked(startVoiceConversation).mockResolvedValue(LISTENING);
    vi.mocked(getVoiceConversationStatus).mockResolvedValue(LISTENING);
    const state = readyPage();
    state.isGenerating = true;
    state.microphone.status = { ...CAPTURED_TRANSCRIPT };

    await state.voiceTurn.start();
    await state.voice.refresh();
    await Promise.resolve();

    expect(armVoiceReply).not.toHaveBeenCalled();
  });

  it("resumes listening only after the spoken reply finished", async () => {
    vi.mocked(startVoiceConversation).mockResolvedValue(status({ phase: "speaking" }));
    vi.mocked(getVoiceConversationStatus).mockResolvedValue(status({ phase: "speaking" }));
    vi.mocked(getMicrophoneStatus).mockResolvedValue({ ...IDLE_MICROPHONE });
    vi.mocked(resumeVoiceListening).mockResolvedValue(LISTENING);
    const state = readyPage();

    await state.voiceTurn.start();
    await state.voice.refresh();
    await Promise.resolve();
    expect(resumeVoiceListening).not.toHaveBeenCalled();

    state.isGenerating = false;
    vi.mocked(getVoiceConversationStatus).mockResolvedValue(FINALIZING);
    await state.voice.refresh();

    await vi.waitFor(() => expect(resumeVoiceListening).toHaveBeenCalledOnce());
    expect(state.voice.status.phase).toBe("listening");
  });

  it("keeps push-to-talk from taking the microphone while a conversation owns it", async () => {
    vi.mocked(startVoiceConversation).mockResolvedValue(LISTENING);
    const state = readyPage();

    await state.voiceTurn.start();
    await state.startMicrophoneCapture();

    expect(state.microphone.status.phase).toBe("recording");
  });

  it("ends the session and keeps a transcript too long to send", async () => {
    const state = readyPage();
    const persist = vi.spyOn(state.history, "persistUserMessage");

    await captureOneTurn(state, {
      ...CAPTURED_TRANSCRIPT,
      transcriptSegments: [
        { text: "word ".repeat(7_000), startMs: 0, endMs: 1_000, isFinal: true, isCorrected: false },
      ],
    });

    await vi.waitFor(() => expect(endVoiceConversation).toHaveBeenCalledOnce());
    // Reopening listening would start a new capture over the transcript, so it is never requested.
    expect(resumeVoiceListening).not.toHaveBeenCalled();
    expect(armVoiceReply).not.toHaveBeenCalled();
    expect(persist).not.toHaveBeenCalled();
    expect(state.voiceTurn.feedback).toBe(
      "This voice turn is over the 32 KiB text limit, so it was not sent. Its transcript was kept.",
    );
    expect(state.voice.status.active).toBe(false);
    // The voice feedback carries the reason, so nothing claims a copy into the draft was tried.
    expect(state.microphoneTranscriptDraftFeedback).toBe("");
    // Kept means untouched: still the captured turn, and not copied into the draft.
    expect(state.microphone.status.phase).toBe("captured");
    expect(state.microphone.status.transcriptSegments).toHaveLength(1);
    expect(state.prompt).toBe("");
  });

  /** Makes the send path throw after it stored the turn and emptied the draft, so only the reply is missing. */
  function throwAfterSending(state: PageState): void {
    vi.spyOn(console, "warn").mockImplementation(() => {});
    vi.spyOn(state, "sendMessage").mockImplementation(async () => {
      state.prompt = "";
      throw new Error("send path failed");
    });
  }

  it("ends with the turn in the draft when sending it throws", async () => {
    const state = readyPage();
    vi.spyOn(console, "warn").mockImplementation(() => {});
    vi.spyOn(state, "sendMessage").mockRejectedValue(new Error("send path failed"));

    await captureOneTurn(state);

    await vi.waitFor(() => expect(state.voice.status.active).toBe(false));
    // Listening again would only end the next turn, because the draft is no longer empty.
    expect(resumeVoiceListening).not.toHaveBeenCalled();
    expect(state.prompt).toBe(TRANSCRIPT);
    expect(state.voiceTurn.feedback).toBe("The voice turn was not sent. The transcript stays in your draft.");
  });

  it("says that a turn failed when listening resumes after it", async () => {
    const state = readyPage();
    throwAfterSending(state);

    await captureOneTurn(state);

    await vi.waitFor(() => expect(resumeVoiceListening).toHaveBeenCalledOnce());
    await vi.waitFor(() =>
      expect(state.voiceTurn.feedback).toBe("Something went wrong with that voice turn, so it may get no reply."),
    );
    expect(state.voice.status.active).toBe(true);
  });

  it("says why when a failed turn can neither resume nor continue", async () => {
    const state = readyPage();
    throwAfterSending(state);
    vi.mocked(resumeVoiceListening).mockRejectedValue("microphone_failed");

    await captureOneTurn(state);

    await vi.waitFor(() => expect(state.voice.status.active).toBe(false));
    // Ending clears the store's error, so the resume failure has to be carried into the voice feedback.
    await vi.waitFor(() => expect(state.voiceTurn.feedback).toBe("The microphone could not start listening."));
  });

  it("shows the first failure, not the one its recovery then ran into", async () => {
    const state = readyPage();
    // The native session is already gone after the first failure, so recovery only learns that it is not active.
    vi.mocked(resumeVoiceListening).mockRejectedValueOnce("microphone_failed").mockRejectedValue("not_active");

    await state.voiceTurn.start();
    vi.mocked(getMicrophoneStatus).mockResolvedValue({ ...IDLE_MICROPHONE });
    vi.mocked(getVoiceConversationStatus).mockResolvedValue(FINALIZING);
    await state.voice.refresh();

    await vi.waitFor(() => expect(state.voice.status.active).toBe(false));
    await vi.waitFor(() => expect(state.voiceTurn.feedback).toBe("The microphone could not start listening."));
    expect(resumeVoiceListening).toHaveBeenCalledTimes(2);
  });

  describe("what an ended session leaves on screen", () => {
    /** A page whose last session ended by itself, or whose start was refused. */
    function endedPage(): PageState {
      const state = readyPage();
      state.microphone.status = { ...CAPTURED_TRANSCRIPT };
      state.voiceTurn.feedback = "The voice turn was not sent. The transcript stays in your draft.";
      state.voice.error = "Local speech is unavailable, so the spoken reply cannot start.";
      return state;
    }

    const actions: [string, (state: PageState) => Promise<unknown>][] = [
      ["a new push-to-talk capture", (state) => state.startMicrophoneCapture()],
      ["a discard", (state) => state.discardMicrophoneCapture()],
      ["a transcript correction", (state) => state.correctMicrophoneTranscript(0, "Corrected.")],
      ["a new chat", (state) => state.startNewChat()],
      [
        "sending the draft",
        (state) => {
          vi.spyOn(state.history, "persistUserMessage").mockResolvedValue({
            conversationId: "conversation",
            requestMessageId: "request",
          });
          state.prompt = TRANSCRIPT;
          return state.sendMessage();
        },
      ],
    ];

    it.each(actions)("is cleared by %s", async (_name, act) => {
      const state = endedPage();
      state.microphoneTranscriptDraftFeedback = "Transcript added to the editable draft. Nothing was sent.";

      await act(state);

      expect(state.voiceTurn.feedback).toBe("");
      expect(state.voice.error).toBeNull();
      expect(state.microphoneTranscriptDraftFeedback).toBe("");
    });

    it("stays when a transcript correction is refused, which is reported", async () => {
      const state = endedPage();
      vi.mocked(correctMicrophoneTranscript).mockRejectedValue("invalid_text");

      await state.correctMicrophoneTranscript(0, "Corrected.");

      expect(state.microphoneTranscriptDraftError).toBe(true);
      expect(state.microphoneTranscriptDraftFeedback).toBe("The correction was not saved.");
      expect(state.voiceTurn.feedback).not.toBe("");
    });

    it("stays while a session is active, where its error is still the current one", async () => {
      const state = endedPage();
      state.voice.status = LISTENING;

      await state.correctMicrophoneTranscript(0, "Corrected.");

      expect(state.voice.error).not.toBeNull();
      expect(state.voiceTurn.feedback).not.toBe("");
    });
  });

  describe("on the real 200 ms status poll", () => {
    beforeEach(() => {
      vi.useFakeTimers();
      // An idle microphone runs no poll of its own, so only the turn decision reads the microphone status.
      vi.mocked(getMicrophoneStatus).mockResolvedValue({ ...IDLE_MICROPHONE });
    });

    afterEach(() => {
      vi.useRealTimers();
    });

    it("submits a capture that became ready between polls on the next tick", async () => {
      const state = readyPage();
      vi.spyOn(state.history, "persistUserMessage").mockResolvedValue({
        conversationId: "conversation",
        requestMessageId: "request",
      });
      await state.voiceTurn.start();
      await vi.advanceTimersByTimeAsync(0);
      vi.mocked(getMicrophoneStatus).mockResolvedValue({ ...CAPTURED_TRANSCRIPT });

      await vi.advanceTimersByTimeAsync(199);
      expect(armVoiceReply).not.toHaveBeenCalled();
      await vi.advanceTimersByTimeAsync(1);
      expect(armVoiceReply).toHaveBeenCalledOnce();
      expect(inference.startChat).toHaveBeenCalledOnce();
    });

    it("drops a status that arrives during a decision and acts on the next poll instead", async () => {
      const state = readyPage();
      await state.voiceTurn.start();
      await vi.advanceTimersByTimeAsync(0);
      let release!: (next: MicrophoneStatus) => void;
      vi.mocked(getMicrophoneStatus).mockReturnValueOnce(new Promise((resolve) => (release = resolve)));
      const readsBefore = vi.mocked(getMicrophoneStatus).mock.calls.length;

      // This poll's decision waits on the held microphone read.
      await vi.advanceTimersByTimeAsync(200);
      expect(getMicrophoneStatus).toHaveBeenCalledTimes(readsBefore + 1);
      // The capture becomes ready. Setting the stored status is what makes this test bite: while the first read is
      // held, a second `microphone.refresh()` returns at once, so an unguarded second decision would act on this
      // status and submit. With the guard, the next poll's decision returns before it reads anything.
      vi.mocked(getMicrophoneStatus).mockResolvedValue({ ...CAPTURED_TRANSCRIPT });
      state.microphone.status = { ...CAPTURED_TRANSCRIPT };
      await vi.advanceTimersByTimeAsync(200);
      expect(getMicrophoneStatus).toHaveBeenCalledTimes(readsBefore + 1);
      expect(armVoiceReply).not.toHaveBeenCalled();

      // The held read finishes with the stale idle status; the dropped status is not replayed afterwards.
      release({ ...IDLE_MICROPHONE });
      await vi.advanceTimersByTimeAsync(0);
      expect(getMicrophoneStatus).toHaveBeenCalledTimes(readsBefore + 1);
      expect(armVoiceReply).not.toHaveBeenCalled();

      // The next poll delivers the ready capture again, so nothing is lost.
      await vi.advanceTimersByTimeAsync(200);
      expect(armVoiceReply).toHaveBeenCalledOnce();
    });
  });
});
