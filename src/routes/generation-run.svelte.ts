/** Bookkeeping for the one chat or image run the page may have in flight. */

import { cancelChat, cancelImageGeneration } from "#lib/inference.ts";

export const IDLE_STAGE = -1;
export const STARTING_STAGE = 0;
export const STREAMING_STAGE = 1;

/** Which native command family owns the active run, so a cancel reaches the right one. */
export type GenerationKind = "chat" | "image";

/**
 * Asks the native `kind` command family to cancel one run, and never throws.
 *
 * A rejected cancel is logged and returned as `false`, so a caller can let the user retry Stop instead of
 * treating the still-running generation as failed. A resolved `false` means no matching native run was registered
 * (normally because it had already ended, or outside Tauri), so it counts as sent.
 */
export async function sendNativeCancel(kind: GenerationKind, runId: string): Promise<boolean> {
  try {
    await (kind === "image" ? cancelImageGeneration(runId) : cancelChat(runId));
    return true;
  } catch (error) {
    console.warn(`Could not cancel the ${kind} run`, error);
    return false;
  }
}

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
  /**
   * Set on Stop. It blocks repeat presses, tells a run whose native id arrives later to send its stop then, and is
   * cleared again when a cancel fails so Stop can be retried.
   */
  cancellationRequested = false;
  /**
   * True from the moment the active run is over (its terminal event, or a chat start that was rejected) until
   * `finish`: only the history refresh is left. Stop does nothing then, so it cannot write over the run's final
   * text (#296).
   */
  finalizing = false;
  kind: GenerationKind | null = null;

  /** Marks a new run of `kind` as active and returns its number. */
  begin(kind: GenerationKind): number {
    this.isGenerating = true;
    this.kind = kind;
    this.cancellationRequested = false;
    this.finalizing = false;
    this.activeRunId = null;
    return ++this.generation;
  }

  /** Whether `run` is still the newest run, so its events may change page state. */
  isCurrent(run: number): boolean {
    return run === this.generation;
  }

  /** Records that `run`, if still the newest, is over and is only waiting to be finished. */
  markFinalizing(run: number): void {
    if (run === this.generation) this.finalizing = true;
  }

  /** Clears transient state when the active generation ends. */
  finish(run: number): void {
    if (run !== this.generation) return;
    this.finalizing = false;
    this.isGenerating = false;
    this.activeStage = IDLE_STAGE;
    this.activeRunId = null;
    this.activeAssistantId = null;
    this.cancellationRequested = false;
    this.kind = null;
  }

  /**
   * Sends the stop for the active run's native `runId`. If the cancel fails while that run is still active,
   * `cancellationRequested` is cleared so Stop can be pressed again. Resolves to whether the cancel was sent.
   */
  async cancelActive(runId: string): Promise<boolean> {
    const run = this.generation;
    const sent = await sendNativeCancel(this.kind ?? "chat", runId);
    if (!sent && this.isCurrent(run)) this.cancellationRequested = false;
    return sent;
  }

  /** Cancels any native run and retires it at once, so a late event from it is dropped. */
  retire(): void {
    // A failed cancel here is logged by `sendNativeCancel`; the retired run's later events are dropped anyway.
    if (this.activeRunId && this.kind) void sendNativeCancel(this.kind, this.activeRunId);
    this.activeStage = IDLE_STAGE;
    this.generation += 1;
    this.finalizing = false;
    this.isGenerating = false;
    this.activeRunId = null;
    this.activeAssistantId = null;
    this.cancellationRequested = false;
    this.kind = null;
  }
}
