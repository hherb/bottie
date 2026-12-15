//! Unit tests for the end-of-turn machine; a child module so it reaches private fields and helpers.

use std::time::Duration;

use super::*;

/// Returns a monotonic anchor every test derives its offsets from.
fn clock() -> Instant {
    Instant::now()
}

fn at(base: Instant, milliseconds: u64) -> Instant {
    base + Duration::from_millis(milliseconds)
}

fn end(reason: EndReason) -> EndpointDecision {
    EndpointDecision::End { reason }
}

fn armed_pointer() -> EndPointer {
    let mut pointer = EndPointer::new(EndpointConfig::default());
    pointer.arm();
    pointer
}

/// Feeds the four 20 ms frames that confirm a 60 ms speech onset, leaving the newest speech frame at base + 60 ms.
fn confirm_speech(pointer: &mut EndPointer, start: Instant) {
    for milliseconds in [0, 20, 40, 60] {
        assert_eq!(
            pointer.on_activity(at(start, milliseconds), VoiceActivity::Speech),
            EndpointDecision::Continue
        );
    }
}

fn silence(pointer: &mut EndPointer, now: Instant) -> EndpointDecision {
    pointer.on_activity(now, VoiceActivity::Silence)
}

#[test]
fn first_end_is_final_and_later_input_repeats_it() {
    let base = clock();
    let mut pointer = armed_pointer();
    confirm_speech(&mut pointer, base);
    assert_eq!(
        pointer.on_transcript(at(base, 100), "are you there?"),
        EndpointDecision::Continue
    );
    let ended = end(EndReason::TerminalPunctuation);
    assert_eq!(silence(&mut pointer, at(base, 540)), ended);
    // Later frames, a new speech run, and a changed transcript all keep the latched decision.
    assert_eq!(silence(&mut pointer, at(base, 3_000)), ended);
    assert_eq!(
        pointer.on_activity(at(base, 3_020), VoiceActivity::Speech),
        ended
    );
    assert_eq!(
        pointer.on_transcript(at(base, 3_040), "different text"),
        ended
    );
    // A new turn is the only thing that reopens the machine.
    pointer.arm();
    assert_eq!(
        silence(&mut pointer, at(base, 4_100)),
        EndpointDecision::Continue
    );
}

#[test]
fn no_end_before_silence_hangover() {
    let base = clock();
    let mut pointer = armed_pointer();
    confirm_speech(&mut pointer, base);
    assert_eq!(
        pointer.on_transcript(at(base, 100), "are you there?"),
        EndpointDecision::Continue
    );
    // 479 ms of silence is never enough, however settled the transcript looks.
    assert_eq!(
        silence(&mut pointer, at(base, 539)),
        EndpointDecision::Continue
    );
    assert_eq!(
        silence(&mut pointer, at(base, 540)),
        end(EndReason::TerminalPunctuation)
    );
}

#[test]
fn silence_timer_resets_when_speech_returns() {
    let base = clock();
    let mut pointer = armed_pointer();
    confirm_speech(&mut pointer, base);
    assert_eq!(
        pointer.on_transcript(at(base, 100), "are you there?"),
        EndpointDecision::Continue
    );
    assert_eq!(
        silence(&mut pointer, at(base, 400)),
        EndpointDecision::Continue
    );
    // Speech returns: the run and the silence timer restart from the newest speech frame.
    for milliseconds in [420, 480] {
        assert_eq!(
            pointer.on_activity(at(base, milliseconds), VoiceActivity::Speech),
            EndpointDecision::Continue
        );
    }
    assert_eq!(
        silence(&mut pointer, at(base, 700)),
        EndpointDecision::Continue
    );
    assert_eq!(
        silence(&mut pointer, at(base, 959)),
        EndpointDecision::Continue
    );
    assert_eq!(
        silence(&mut pointer, at(base, 960)),
        end(EndReason::TerminalPunctuation)
    );
}

#[test]
fn stable_transcript_ends_at_silence_hangover() {
    let base = clock();
    let mut pointer = armed_pointer();
    confirm_speech(&mut pointer, base);
    assert_eq!(
        pointer.on_transcript(at(base, 100), "hello there"),
        EndpointDecision::Continue
    );
    // Two identical partials are stable, but stability alone cannot end a turn early.
    assert_eq!(
        pointer.on_transcript(at(base, 200), "hello there"),
        EndpointDecision::Continue
    );
    assert_eq!(
        silence(&mut pointer, at(base, 539)),
        EndpointDecision::Continue
    );
    assert_eq!(
        silence(&mut pointer, at(base, 540)),
        end(EndReason::StableTranscript)
    );
}

#[test]
fn terminal_punctuation_ends_at_silence_hangover() {
    let base = clock();
    for text in ["done.", "done?", "done!"] {
        let mut pointer = armed_pointer();
        confirm_speech(&mut pointer, base);
        assert_eq!(
            pointer.on_transcript(at(base, 100), text),
            EndpointDecision::Continue
        );
        assert_eq!(
            silence(&mut pointer, at(base, 540)),
            end(EndReason::TerminalPunctuation),
            "{text} should finish the turn"
        );
    }
    // Punctuation that is not sentence-final leaves the turn open.
    let mut pointer = armed_pointer();
    confirm_speech(&mut pointer, base);
    assert_eq!(
        pointer.on_transcript(at(base, 100), "done,"),
        EndpointDecision::Continue
    );
    assert_eq!(
        silence(&mut pointer, at(base, 540)),
        EndpointDecision::Continue
    );
}

#[test]
fn changing_transcript_extends_deadline_then_times_out() {
    let base = clock();
    let mut pointer = armed_pointer();
    confirm_speech(&mut pointer, base);
    assert_eq!(
        pointer.on_transcript(at(base, 100), "one two"),
        EndpointDecision::Continue
    );
    assert_eq!(
        silence(&mut pointer, at(base, 540)),
        EndpointDecision::Continue
    );
    assert_eq!(
        pointer.on_transcript(at(base, 600), "one two three"),
        EndpointDecision::Continue
    );
    assert_eq!(
        silence(&mut pointer, at(base, 810)),
        EndpointDecision::Continue
    );
    assert_eq!(
        pointer.on_transcript(at(base, 900), "one two three four"),
        EndpointDecision::Continue
    );
    assert_eq!(
        silence(&mut pointer, at(base, 1_059)),
        EndpointDecision::Continue
    );
    assert_eq!(
        silence(&mut pointer, at(base, 1_060)),
        end(EndReason::SilenceTimeout)
    );
}

#[test]
fn hard_cap_ends_on_a_late_transcript() {
    let base = clock();
    let mut pointer = armed_pointer();
    confirm_speech(&mut pointer, base);
    assert_eq!(
        pointer.on_transcript(at(base, 100), "half a thought"),
        EndpointDecision::Continue
    );
    assert_eq!(
        silence(&mut pointer, at(base, 540)),
        EndpointDecision::Continue
    );
    // No activity frames arrive; the transcript advances only after the hard silence cap.
    assert_eq!(
        pointer.on_transcript(at(base, 1_259), "half a thought, still"),
        EndpointDecision::Continue
    );
    assert_eq!(
        pointer.on_transcript(at(base, 1_260), "half a thought, still,"),
        end(EndReason::HardCap)
    );
}

#[test]
fn hard_cap_wins_over_a_stable_late_transcript() {
    let base = clock();
    let mut pointer = armed_pointer();
    confirm_speech(&mut pointer, base);
    assert_eq!(
        pointer.on_transcript(at(base, 100), "hello"),
        EndpointDecision::Continue
    );
    assert_eq!(
        silence(&mut pointer, at(base, 540)),
        EndpointDecision::Continue
    );
    // This partial is byte-identical to the previous one, which would normally finish the turn immediately; the
    // silence cap is checked first, so it cannot rescue a turn that has already aged out.
    assert_eq!(
        pointer.on_transcript(at(base, 1_300), "hello"),
        end(EndReason::HardCap)
    );
}

#[test]
fn empty_turn_ends_with_no_speech() {
    let base = clock();
    let mut pointer = armed_pointer();
    confirm_speech(&mut pointer, base);
    assert_eq!(
        silence(&mut pointer, at(base, 759)),
        EndpointDecision::Continue
    );
    assert_eq!(
        silence(&mut pointer, at(base, 760)),
        end(EndReason::NoSpeech)
    );
}

#[test]
fn short_speech_blip_does_not_restart_the_empty_turn_timer() {
    let base = clock();
    let mut pointer = armed_pointer();
    confirm_speech(&mut pointer, base);
    // A silence frame closes the first speech run, so the next speech frame opens a new one.
    assert_eq!(
        silence(&mut pointer, at(base, 80)),
        EndpointDecision::Continue
    );
    // One 20 ms run is far below the deliberate-speech minimum, so it never moves a timer.
    assert_eq!(
        pointer.on_activity(at(base, 400), VoiceActivity::Speech),
        EndpointDecision::Continue
    );
    assert_eq!(
        silence(&mut pointer, at(base, 700)),
        EndpointDecision::Continue
    );
    assert_eq!(
        silence(&mut pointer, at(base, 760)),
        end(EndReason::NoSpeech)
    );
}

#[test]
fn blank_transcript_is_not_completed_speech() {
    let base = clock();
    let mut pointer = armed_pointer();
    confirm_speech(&mut pointer, base);
    assert_eq!(
        pointer.on_transcript(at(base, 100), "   "),
        EndpointDecision::Continue
    );
    // Repeated blank text is "stable" but is still no transcript at all.
    assert_eq!(
        pointer.on_transcript(at(base, 200), "   "),
        EndpointDecision::Continue
    );
    assert_eq!(
        silence(&mut pointer, at(base, 760)),
        end(EndReason::NoSpeech)
    );
}

#[test]
fn unarmed_pointer_ignores_activity_and_transcripts() {
    let base = clock();
    let mut pointer = EndPointer::new(EndpointConfig::default());
    assert_eq!(
        pointer.on_activity(at(base, 0), VoiceActivity::Speech),
        EndpointDecision::Continue
    );
    assert_eq!(
        pointer.on_activity(at(base, 10_000), VoiceActivity::Silence),
        EndpointDecision::Continue
    );
    assert_eq!(
        pointer.on_transcript(at(base, 10_000), "done."),
        EndpointDecision::Continue
    );
    pointer.arm();
    confirm_speech(&mut pointer, at(base, 20_000));
    assert_eq!(
        pointer.on_transcript(at(base, 20_100), "done."),
        EndpointDecision::Continue
    );
    assert_eq!(
        silence(&mut pointer, at(base, 20_540)),
        end(EndReason::TerminalPunctuation)
    );
}

#[test]
fn reset_returns_the_machine_to_idle() {
    let base = clock();
    let mut pointer = armed_pointer();
    confirm_speech(&mut pointer, base);
    pointer.reset();
    assert_eq!(
        silence(&mut pointer, at(base, 500)),
        EndpointDecision::Continue
    );
    assert_eq!(
        pointer.on_transcript(at(base, 600), "done."),
        EndpointDecision::Continue
    );
}

#[test]
fn stable_text_that_changes_again_does_not_end_at_the_hangover() {
    let base = clock();
    let mut pointer = armed_pointer();
    confirm_speech(&mut pointer, base);
    for (milliseconds, text) in [(100, "hello"), (200, "hello"), (300, "hello world")] {
        assert_eq!(
            pointer.on_transcript(at(base, milliseconds), text),
            EndpointDecision::Continue
        );
    }
    // The newest pair differs, so the earlier stability no longer counts: the changing-text deadlines apply.
    assert_eq!(
        silence(&mut pointer, at(base, 540)),
        EndpointDecision::Continue
    );
    assert_eq!(
        silence(&mut pointer, at(base, 810)),
        EndpointDecision::Continue
    );
    assert_eq!(
        silence(&mut pointer, at(base, 1_060)),
        end(EndReason::SilenceTimeout)
    );
}

#[test]
fn hard_cap_below_the_extensions_times_out_at_the_hangover() {
    let base = clock();
    let mut pointer = EndPointer::new(EndpointConfig {
        hard_cap_ms: 700,
        ..EndpointConfig::default()
    });
    pointer.arm();
    confirm_speech(&mut pointer, base);
    assert_eq!(
        pointer.on_transcript(at(base, 100), "one two"),
        EndpointDecision::Continue
    );
    assert_eq!(
        silence(&mut pointer, at(base, 539)),
        EndpointDecision::Continue
    );
    // A changing transcript gets no extension, so the turn ends at the 480 ms hangover, before the cap.
    assert_eq!(
        silence(&mut pointer, at(base, 540)),
        end(EndReason::SilenceTimeout)
    );
}

#[test]
fn an_extension_must_end_before_the_hard_cap() {
    let cases: [(u64, &[u64]); 4] = [(700, &[]), (750, &[]), (800, &[750]), (1_000, &[750])];
    for (hard_cap_ms, expected) in cases {
        let mut pointer = EndPointer::new(EndpointConfig {
            hard_cap_ms,
            ..EndpointConfig::default()
        });
        for &extension in expected {
            assert_eq!(pointer.next_deadline(), Some(extension), "{hard_cap_ms}");
            pointer.silence_deadline_ms = extension;
        }
        assert_eq!(pointer.next_deadline(), None, "{hard_cap_ms}");
    }
}

#[test]
fn transcript_before_confirmed_speech_starts_no_timer() {
    let base = clock();
    let mut pointer = armed_pointer();
    // One 20 ms speech frame is only an onset blip, so the transcript has no speech frame to time against.
    assert_eq!(
        pointer.on_activity(at(base, 0), VoiceActivity::Speech),
        EndpointDecision::Continue
    );
    assert_eq!(
        pointer.on_transcript(at(base, 10), "done."),
        EndpointDecision::Continue
    );
    assert_eq!(
        silence(&mut pointer, at(base, 5_000)),
        EndpointDecision::Continue
    );
    // Once speech is confirmed, the early transcript counts and the hangover runs from the newest speech frame.
    confirm_speech(&mut pointer, at(base, 6_000));
    assert_eq!(
        silence(&mut pointer, at(base, 6_539)),
        EndpointDecision::Continue
    );
    assert_eq!(
        silence(&mut pointer, at(base, 6_540)),
        end(EndReason::TerminalPunctuation)
    );
}

#[test]
fn first_speech_at_is_the_start_of_the_first_confirmed_run() {
    let base = clock();
    let mut pointer = armed_pointer();
    assert_eq!(pointer.first_speech_at(), None);
    // A blip closed by silence never confirms, so it sets nothing.
    pointer.on_activity(at(base, 0), VoiceActivity::Speech);
    silence(&mut pointer, at(base, 20));
    assert_eq!(pointer.first_speech_at(), None);
    // The confirming frame is at +160 ms, but the recorded instant is where that run began.
    confirm_speech(&mut pointer, at(base, 100));
    assert_eq!(pointer.first_speech_at(), Some(at(base, 100)));
    // A later run does not move it.
    silence(&mut pointer, at(base, 200));
    confirm_speech(&mut pointer, at(base, 300));
    assert_eq!(pointer.first_speech_at(), Some(at(base, 100)));
    // Arming a new turn clears it.
    pointer.arm();
    assert_eq!(pointer.first_speech_at(), None);
}

#[test]
fn a_run_confirms_at_exactly_min_speech_and_not_before() {
    let base = clock();
    let mut pointer = armed_pointer();
    // Three 20 ms frames span 40 ms, under the 60 ms onset.
    for milliseconds in [0, 20, 40] {
        pointer.on_activity(at(base, milliseconds), VoiceActivity::Speech);
    }
    assert_eq!(pointer.first_speech_at(), None);
    pointer.on_activity(at(base, 60), VoiceActivity::Speech);
    assert_eq!(pointer.first_speech_at(), Some(base));
}

#[test]
fn arming_mid_run_does_not_carry_the_run_into_the_new_turn() {
    let base = clock();
    let mut pointer = armed_pointer();
    confirm_speech(&mut pointer, base);
    pointer.arm();
    // The run start is the only confirmation state, so a stale one would confirm this first frame at once.
    pointer.on_activity(at(base, 80), VoiceActivity::Speech);
    assert_eq!(pointer.first_speech_at(), None);
}
