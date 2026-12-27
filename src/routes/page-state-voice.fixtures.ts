/** Shared statuses and failures for the voice conversation tests. */

import { vi } from "vitest";

import type { ModelInfo } from "#lib/inference.ts";
import type { MicrophoneStatus } from "#lib/microphone.ts";
import { INITIAL_VOICE_CONVERSATION_STATUS, type VoiceConversationStatus } from "#lib/voice-conversation.ts";
import type { PageState } from "./page-state.svelte";

export const LOCAL_MODEL: ModelInfo = {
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

export const IDLE_MICROPHONE: MicrophoneStatus = {
  phase: "idle",
  permission: "prompt",
  durationMs: 0,
  maxDurationMs: 60_000,
  sampleRateHz: null,
  channels: null,
  retainedByteSize: 0,
  inputLevel: 0,
  voiceActivity: null,
  voiceSegments: [],
  transcriptionPhase: "idle",
  transcriptSegments: [],
  transcriptionErrorCode: null,
  speechDetectionErrorCode: null,
  errorCode: null,
  latency: { inputReadyMs: null, firstTranscriptMs: null, finalTranscriptMs: null },
};

export const RECORDING_MICROPHONE: MicrophoneStatus = {
  ...IDLE_MICROPHONE,
  phase: "recording",
  permission: "granted",
  transcriptionPhase: "listening",
  inputLevel: 0.02,
  voiceActivity: "silence",
};

export const CAPTURED_TRANSCRIPT: MicrophoneStatus = {
  ...IDLE_MICROPHONE,
  phase: "captured",
  permission: "granted",
  durationMs: 2_400,
  transcriptionPhase: "ready",
  transcriptSegments: [
    { text: "Draft the release note locally.", startMs: 0, endMs: 1_200, isFinal: true, isCorrected: false },
    { text: "Keep it short.", startMs: 1_300, endMs: 2_100, isFinal: true, isCorrected: false },
  ],
};

export const TRANSCRIPT = "Draft the release note locally.\nKeep it short.";

/** Builds one active conversation status. */
export function status(patch: Partial<VoiceConversationStatus> = {}): VoiceConversationStatus {
  return { ...INITIAL_VOICE_CONVERSATION_STATUS, active: true, phase: "listening", ...patch };
}

export const LISTENING = status();
export const THINKING = status({ phase: "thinking" });
export const FINALIZING = status({ phase: "finalizing" });
export const INACTIVE = { ...INITIAL_VOICE_CONVERSATION_STATUS };

/** Makes the send path throw after it stored the turn, so only the reply is missing; `draft` was typed since. */
export function throwAfterSending(state: PageState, draft = ""): void {
  vi.spyOn(console, "warn").mockImplementation(() => {});
  vi.spyOn(state, "sendMessage").mockImplementation(async () => {
    state.prompt = draft;
    throw new Error("send path failed");
  });
}
