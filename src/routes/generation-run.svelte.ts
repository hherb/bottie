/** Bookkeeping for the one chat or image run the page may have in flight. */

import { cancelChat, cancelImageGeneration } from "$lib/inference";

export const IDLE_STAGE = -1;
export const STARTING_STAGE = 0;
export const STREAMING_STAGE = 1;

/** Which native command family owns the active run, so a cancel reaches the right one. */
export type GenerationKind = "chat" | "image";

/**
 * Tracks the active run shared by chat and image generation.
 *
 * Every run gets a new number from `begin`. Event handlers capture that number and compare it with
 * `isCurrent`, so an event from a retired run (replaced by a newer run or abandoned by "New chat") is
 * ignored instead of landing in the wrong conversation. Stopping does not retire a run: its `cancelled`
 * event must still arrive to finish the partial reply.
 */
export class GenerationRunState {
  isGenerating = $state(false);
  /** `IDLE_STAGE`, `STARTING_STAGE` or `STREAMING_STAGE`; drives the chat progress indicator. */
  activeStage = $state(IDLE_STAGE);
  /** Native run id, known once the native side accepted the run or sent its first event. */
  activeRunId = $state<string | null>(null);
  /** Presentation id of the assistant message a chat run is streaming into. */
  activeAssistantId = $state<number | null>(null);
  /** Number of the newest run; any other number belongs to a retired run. */
  generation = 0;
  /** Set when the user asked to stop before the native run id was known, so the stop is sent once it is. */
  cancellationRequested = false;
  kind: GenerationKind | null = null;

  /** Marks a new run of `kind` as active and returns its number. */
  begin(kind: GenerationKind): number {
    this.isGenerating = true;
    this.kind = kind;
    this.cancellationRequested = false;
    this.activeRunId = null;
    return ++this.generation;
  }

  /** Whether `run` is still the newest run, so its events may change page state. */
  isCurrent(run: number): boolean {
    return run === this.generation;
  }

  /** Clears transient state when the active generation ends. */
  finish(run: number): void {
    if (run !== this.generation) return;
    this.isGenerating = false;
    this.activeStage = IDLE_STAGE;
    this.activeRunId = null;
    this.activeAssistantId = null;
    this.cancellationRequested = false;
    this.kind = null;
  }

  /** Sends the cancel for one native run to the command family that owns the active run. */
  cancelNative(runId: string): void {
    if (this.kind === "image") void cancelImageGeneration(runId);
    else void cancelChat(runId);
  }

  /** Cancels any native run and retires it at once, so a late event from it is dropped. */
  retire(): void {
    if (this.activeRunId) this.cancelNative(this.activeRunId);
    this.activeStage = IDLE_STAGE;
    this.generation += 1;
    this.isGenerating = false;
    this.activeRunId = null;
    this.activeAssistantId = null;
    this.cancellationRequested = false;
    this.kind = null;
  }
}
