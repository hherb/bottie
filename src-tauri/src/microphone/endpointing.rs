//! Deterministic end-of-turn decisions over native voice activity and partial transcript text.
//!
//! The machine answers one question per capture: has the user finished speaking? It owns no threads, performs no I/O,
//! and never reads the clock itself, so every rule is reproducible from the `Instant` values a caller supplies.
//!
//! Ordering contract: **voice activity decides silence, the transcript decides completeness, and the timers decide when
//! to stop waiting.** Every timer is relative to the newest confirmed speech frame and never to the arrival time of a
//! transcript, so a slow recognition pass can never hold a turn open on its own.
//!
//! The activity it consumes is the energy detector's debounced output, so every timer here starts after that detector's
//! own onset and release confirmation: real silence before a hangover fires is the hangover plus the release delay.

use std::time::Instant;

use serde::Serialize;

use super::vad::VoiceActivity;

/// Silence deadline used while the transcript is still changing, first extension.
const CHANGING_EXTENSION_MS: u64 = 750;
/// Silence deadline used while the transcript is still changing, second and final extension.
const CHANGING_EXTENSION_FINAL_MS: u64 = 1_000;

/// Stable reason one turn ended without the user pressing Stop.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum EndReason {
    /// The newest two partials were byte-identical, so local recognition has settled.
    StableTranscript,
    /// The newest partial ended in sentence-final punctuation.
    TerminalPunctuation,
    /// The silence deadline expired while the transcript was still changing.
    SilenceTimeout,
    /// Confirmed speech produced no transcript at all within the empty-turn window.
    NoSpeech,
    /// The hard silence cap expired before any other rule could decide.
    HardCap,
}

/// One path-free end-of-turn decision for the current capture.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum EndpointDecision {
    /// Keep listening; no rule has finished the turn yet.
    Continue,
    /// Finish the turn now for exactly one reason.
    End {
        /// Which rule finished the turn.
        reason: EndReason,
    },
}

/// Timing policy for automatic end-of-turn detection.
///
/// The defaults follow the endpointing design: a 480 ms silence hangover, changes allowed to extend it to
/// 750 ms and then 1,000 ms, a 1,200 ms hard cap, and 700 ms of silence before an empty turn is reported as
/// [`EndReason::NoSpeech`]. These are measured on the energy detector's debounced activity, so each one runs on top of
/// that detector's 60 ms onset and 200 ms release confirmation rather than from the raw audio.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct EndpointConfig {
    /// Shortest speech run that counts as the user having started a turn.
    pub min_speech_ms: u64,
    /// Silence after the newest speech frame before a settled transcript ends the turn.
    pub silence_hangover_ms: u64,
    /// Absolute silence ceiling that overrides every other rule.
    pub hard_cap_ms: u64,
    /// Silence after speech before a turn with no transcript at all is abandoned.
    pub empty_turn_silence_ms: u64,
}

impl Default for EndpointConfig {
    fn default() -> Self {
        Self {
            min_speech_ms: 60,
            silence_hangover_ms: 480,
            hard_cap_ms: 1_200,
            empty_turn_silence_ms: 700,
        }
    }
}

/// Deterministic end-of-turn state for one armed capture.
pub(super) struct EndPointer {
    config: EndpointConfig,
    armed: bool,
    speech_run_started_at: Option<Instant>,
    speech_run_confirmed: bool,
    last_speech_at: Option<Instant>,
    silence_deadline_ms: u64,
    transcript: Option<String>,
    transcript_stable: bool,
    saw_transcript: bool,
    /// Instant of the first confirmed speech run; the caller turns it into a capture offset for recognition cadence.
    first_speech_at: Option<Instant>,
    finished: Option<EndReason>,
}

impl Default for EndPointer {
    fn default() -> Self {
        Self::new(EndpointConfig::default())
    }
}

impl EndPointer {
    /// Creates one idle machine under an explicit timing policy.
    pub(super) fn new(config: EndpointConfig) -> Self {
        Self {
            config,
            armed: false,
            speech_run_started_at: None,
            speech_run_confirmed: false,
            last_speech_at: None,
            silence_deadline_ms: config.silence_hangover_ms,
            transcript: None,
            transcript_stable: false,
            saw_transcript: false,
            first_speech_at: None,
            finished: None,
        }
    }

    /// Arms this machine for one new turn, discarding every earlier decision.
    ///
    /// Every timer here is relative to the last confirmed speech frame, so arming records no anchor of its own.
    pub(super) fn arm(&mut self) {
        self.clear_turn();
        self.armed = true;
    }

    /// Applies one frame of voice activity and returns the resulting decision.
    ///
    /// The caller applies every frame in order, so a speech run is one contiguous sequence of [`VoiceActivity::Speech`]
    /// frames closed by a [`VoiceActivity::Silence`] frame. A run shorter than [`EndpointConfig::min_speech_ms`] is
    /// treated as an onset blip: it neither starts nor extends a turn and never restarts any timer, so a microphone click
    /// or a single noisy frame cannot postpone or produce an end-of-turn decision.
    pub(super) fn on_activity(
        &mut self,
        now: Instant,
        activity: VoiceActivity,
    ) -> EndpointDecision {
        if !self.armed {
            return EndpointDecision::Continue;
        }
        if let Some(reason) = self.finished {
            return EndpointDecision::End { reason };
        }
        match activity {
            VoiceActivity::Speech => self.on_speech_frame(now),
            VoiceActivity::Silence => {
                self.speech_run_started_at = None;
                self.speech_run_confirmed = false;
                self.evaluate(now)
            }
        }
    }

    /// Applies one partial transcript and returns the resulting decision.
    ///
    /// The arrival time is used only to evaluate timers anchored at the newest speech frame. It never restarts a
    /// silence timer, so a late transcript cannot extend a turn past [`EndpointConfig::hard_cap_ms`].
    pub(super) fn on_transcript(&mut self, now: Instant, text: &str) -> EndpointDecision {
        if !self.armed {
            return EndpointDecision::Continue;
        }
        if let Some(reason) = self.finished {
            return EndpointDecision::End { reason };
        }
        self.transcript_stable = self
            .transcript
            .as_deref()
            .is_some_and(|previous| previous == text);
        self.saw_transcript |= !text.trim().is_empty();
        self.transcript = Some(text.to_owned());
        self.evaluate(now)
    }

    /// Reports when the first speech run of this turn started, if speech has been confirmed.
    pub(super) fn first_speech_at(&self) -> Option<Instant> {
        self.first_speech_at
    }

    /// Reports the latched end-of-turn reason, if this turn has already finished.
    pub(super) fn finished(&self) -> Option<EndReason> {
        self.finished
    }

    /// Clears every decision and returns this machine to idle.
    pub(super) fn reset(&mut self) {
        self.clear_turn();
        self.armed = false;
    }

    /// Confirms a speech run only once it is long enough to be deliberate speech.
    fn on_speech_frame(&mut self, now: Instant) -> EndpointDecision {
        let started = *self.speech_run_started_at.get_or_insert(now);
        if elapsed_ms(started, now) >= self.config.min_speech_ms {
            self.speech_run_confirmed = true;
            if self.first_speech_at.is_none() {
                self.first_speech_at = Some(started);
            }
        }
        if self.speech_run_confirmed {
            self.last_speech_at = Some(now);
            self.silence_deadline_ms = self.config.silence_hangover_ms;
        }
        EndpointDecision::Continue
    }

    /// Latches the first end-of-turn decision so later frames cannot reopen a finished turn.
    ///
    /// The wiring calls this machine until it reports `End`; without the latch a transcript that arrives during the
    /// same hangover window could pull the caller back to `Continue` and delay the turn. Re-arming clears the latch.
    fn evaluate(&mut self, now: Instant) -> EndpointDecision {
        let decision = self.evaluate_inner(now);
        if let EndpointDecision::End { reason } = decision {
            self.finished = Some(reason);
        }
        decision
    }

    /// Evaluates every timer against the newest confirmed speech frame.
    fn evaluate_inner(&mut self, now: Instant) -> EndpointDecision {
        let Some(last_speech_at) = self.last_speech_at else {
            return EndpointDecision::Continue;
        };
        let silence_ms = elapsed_ms(last_speech_at, now);
        if silence_ms >= self.config.hard_cap_ms {
            return EndpointDecision::End {
                reason: EndReason::HardCap,
            };
        }
        if !self.saw_transcript {
            return if silence_ms >= self.config.empty_turn_silence_ms {
                EndpointDecision::End {
                    reason: EndReason::NoSpeech,
                }
            } else {
                EndpointDecision::Continue
            };
        }
        if let Some(reason) = self.settled_reason() {
            return if silence_ms >= self.config.silence_hangover_ms {
                EndpointDecision::End { reason }
            } else {
                EndpointDecision::Continue
            };
        }
        if silence_ms < self.silence_deadline_ms {
            return EndpointDecision::Continue;
        }
        match self.next_deadline() {
            Some(deadline) => {
                self.silence_deadline_ms = deadline;
                EndpointDecision::Continue
            }
            None => EndpointDecision::End {
                reason: EndReason::SilenceTimeout,
            },
        }
    }

    /// Returns why the newest transcript looks finished, if it does.
    fn settled_reason(&self) -> Option<EndReason> {
        if self.transcript_stable {
            return Some(EndReason::StableTranscript);
        }
        if self
            .transcript
            .as_deref()
            .is_some_and(ends_with_terminal_punctuation)
        {
            return Some(EndReason::TerminalPunctuation);
        }
        None
    }

    /// Returns one bounded extension for a transcript that is still changing.
    fn next_deadline(&self) -> Option<u64> {
        let candidate = if self.silence_deadline_ms < CHANGING_EXTENSION_MS {
            CHANGING_EXTENSION_MS
        } else if self.silence_deadline_ms < CHANGING_EXTENSION_FINAL_MS {
            CHANGING_EXTENSION_FINAL_MS
        } else {
            return None;
        };
        (candidate < self.config.hard_cap_ms).then_some(candidate)
    }

    /// Clears the per-turn state without changing whether this machine is armed.
    fn clear_turn(&mut self) {
        self.speech_run_started_at = None;
        self.speech_run_confirmed = false;
        self.last_speech_at = None;
        self.silence_deadline_ms = self.config.silence_hangover_ms;
        self.transcript = None;
        self.transcript_stable = false;
        self.saw_transcript = false;
        self.first_speech_at = None;
        self.finished = None;
    }
}

/// Reports whether trimmed text ends in sentence-final punctuation.
fn ends_with_terminal_punctuation(text: &str) -> bool {
    matches!(text.trim_end().chars().next_back(), Some('.' | '?' | '!'))
}

/// Saturates a monotonic interval into whole milliseconds.
fn elapsed_ms(start: Instant, end: Instant) -> u64 {
    u64::try_from(end.saturating_duration_since(start).as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests;
