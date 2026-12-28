/** Hands-free conversation turns: decides when a voice turn is sent and when listening reopens. */

import { microphoneFeedback } from "#lib/microphone.ts";
import { voiceTurnAction, voiceTurnTranscript, type VoiceConversationStatus } from "#lib/voice-conversation.ts";
import type { PageState } from "./page-state.svelte";

/** The parts of the page a voice turn reads and drives: capture, the draft and the ordinary send path. */
export type VoiceTurnHost = Pick<
  PageState,
  | "voice"
  | "microphone"
  | "isGenerating"
  | "isPersistingMessage"
  | "canSend"
  | "prompt"
  | "sendMessage"
  | "useMicrophoneTranscriptAsText"
  | "microphoneTranscriptDraftError"
  | "clearMicrophoneTranscriptDraftFeedback"
>;

/** Turns the conversation session's status changes into one send or resume decision at a time. */
export class VoiceTurnState {
  /** Why a voice turn could not continue; stays on screen after the session ends, until it is stale. */
  feedback = $state("");
  /** Set once the current conversation turn's transcript entered the ordinary send path. */
  private voiceTurnSubmitted = false;
  /** Keeps one reconciliation from re-entering itself through its own status observer. */
  private voiceReconciling = false;
  /** Set after a recovery resume so a stale capture status cannot request the same resume repeatedly. */
  private voiceResumeRequested = false;

  constructor(private readonly page: VoiceTurnHost) {}

  /** Starts one explicit hands-free conversation over the selected microphone. */
  async start(): Promise<void> {
    if (this.page.microphone.isActive) return;
    this.page.clearMicrophoneTranscriptDraftFeedback();
    this.feedback = "";
    this.voiceTurnSubmitted = false;
    this.voiceResumeRequested = false;
    await this.page.voice.start();
    await this.page.microphone.refresh();
  }
  /** Drops what an ended or refused session left on screen; an active session still owns its feedback. */
  clearEndedFeedback(): void {
    if (this.page.voice.status.active) return;
    this.feedback = "";
    this.page.voice.error = null;
  }
  /** Ends the hands-free conversation and releases native capture. */
  async end(): Promise<void> {
    this.feedback = "";
    this.voiceTurnSubmitted = false;
    this.voiceResumeRequested = false;
    await this.page.voice.end();
  }
  /** Interrupts the spoken reply and its generation, then reopens listening for the next turn. */
  async interrupt(): Promise<void> {
    this.feedback = "";
    this.voiceTurnSubmitted = false;
    this.voiceResumeRequested = false;
    await this.page.voice.interrupt();
  }
  /**
   * Takes at most one conversation turn decision from the latest native status.
   *
   * The native smoke path is fixed: arm the next reply, submit it through the ordinary send path, and reopen
   * listening only after that reply drained or the turn lost its reply before dispatch.
   */
  async reconcile(status: VoiceConversationStatus): Promise<void> {
    if (!status.active) {
      this.voiceTurnSubmitted = false;
      this.voiceResumeRequested = false;
      return;
    }
    // A new capture belongs to a new turn, so the previous turn's markers must not suppress or repeat it.
    if (this.page.microphone.isActive) {
      this.voiceTurnSubmitted = false;
      this.voiceResumeRequested = false;
    }
    // Acquire the re-entrancy guard before any await: two observer calls must never both decide to submit.
    if (this.voiceReconciling) return;
    this.voiceReconciling = true;
    try {
      // Conversation capture opens and closes natively, so the composer's own polling may be idle by now; read the
      // native status before deciding, including the final transcript that arrives after capture stops.
      await this.page.microphone.refresh();
      const action = voiceTurnAction({
        active: status.active,
        phase: status.phase,
        pendingReply: status.pendingReply,
        speechProgress: status.speechProgress,
        busy: this.page.isGenerating || this.page.isPersistingMessage,
        capturing: this.page.microphone.isActive,
        microphone: this.page.microphone.status,
        turnSubmitted: this.voiceTurnSubmitted,
        resumeRequested: this.voiceResumeRequested,
      });
      if (action === "resume") await this.resumeVoiceListening();
      else if (action === "submit") await this.submitVoiceTurn();
      else if (action === "too_long") {
        // The capture is already closed. Ending keeps its transcript visible; resuming would start a new capture
        // over it.
        this.feedback = "This voice turn is over the 32 KiB text limit, so it was not sent. Its transcript was kept.";
        await this.page.voice.end();
      } else if (action === "end") {
        // The conversation view replaces the microphone's own error line, so a failed capture or recognition is
        // carried into voice feedback.
        this.feedback = microphoneFeedback(this.page.microphone.status);
        await this.page.voice.end();
      }
    } catch (error) {
      console.warn("Could not advance the voice conversation turn", error);
      // Sending empties the draft, so it only still holds this turn's transcript if the turn was not sent.
      if (this.page.prompt === voiceTurnTranscript(this.page.microphone.status)) await this.endWithUnsentTurn();
      else {
        const active = this.page.voice.status.active;
        await this.recoverVoiceTurn();
        // Recovery may have ended the session without a reason of its own. A session the user ended needs none.
        if (active && this.feedback === "")
          this.feedback = "Something went wrong with that voice turn, so it may get no reply.";
      }
    } finally {
      this.voiceReconciling = false;
    }
  }
  /** Reopens listening after a drained reply, falling back to ending an unusable session. */
  private async resumeVoiceListening(): Promise<void> {
    this.voiceResumeRequested = true;
    if (await this.page.voice.resume()) return;
    // A reply that is still draining is benign: clear the marker so the next status change retries.
    if (this.page.voice.error === null) {
      this.voiceResumeRequested = false;
      return;
    }
    await this.recoverVoiceTurn();
  }
  /** Hands the finished voice turn to the ordinary send path, preserving it when it cannot be sent. */
  private async submitVoiceTurn(): Promise<void> {
    const transcript = voiceTurnTranscript(this.page.microphone.status);
    if (transcript === null) return;
    if (!this.page.canSend) {
      await this.endWithDraftCopy(
        "A voice turn needs a reachable provider and a selected model.",
        " The transcript stays in your draft.",
      );
      return;
    }
    if (this.page.prompt.trim().length > 0) {
      await this.endWithDraftCopy("Finish or clear your draft first", " · the voice turn was copied into it.");
      return;
    }
    this.voiceTurnSubmitted = true;
    this.voiceResumeRequested = false;
    this.feedback = "";
    if (!(await this.page.voice.armReply())) {
      this.voiceTurnSubmitted = false;
      // A capture that is still closing is benign and retried on the next status change; anything else ends a
      // session that cannot speak.
      if (this.page.voice.error === null) return;
      await this.recoverVoiceTurn();
      return;
    }
    this.page.prompt = transcript;
    if (await this.page.sendMessage()) return;
    await this.endWithUnsentTurn();
  }
  /** Ends after a failed send. The transcript is already the draft, so no other recovery can avoid duplicating it. */
  private async endWithUnsentTurn(): Promise<void> {
    this.voiceTurnSubmitted = false;
    this.feedback = "The voice turn was not sent. The transcript stays in your draft.";
    await this.page.voice.end();
  }
  /** Ends over a turn that cannot be sent; `copied` is only claimed if the draft took it. */
  private async endWithDraftCopy(reason: string, copied: string): Promise<void> {
    this.page.useMicrophoneTranscriptAsText();
    this.feedback = this.page.microphoneTranscriptDraftError ? reason : reason + copied;
    await this.page.voice.end();
  }
  /** Returns to listening when possible, otherwise ends the session so no dead microphone stays armed. */
  private async recoverVoiceTurn(): Promise<void> {
    this.voiceTurnSubmitted = false;
    if (!this.page.voice.status.active) return;
    // Both recovery commands clear the store's error, so keep the reason the turn failed visible.
    const turnError = this.page.voice.error;
    if (await this.page.voice.resume()) return;
    const reason = turnError ?? this.page.voice.error;
    await this.page.voice.end();
    if (reason !== null && this.feedback === "") this.feedback = reason;
  }
}
