use super::capture::error_code;
use super::transcription::RawTranscriptSegment;
use super::vad::MAX_VOICE_SEGMENTS;
use super::*;
use cpal::ErrorKind;

const TRANSCRIPT_TEXT_LIMIT: usize = 4_000;

#[test]
fn reports_exact_session_latency_endpoints_and_saturates_milliseconds() {
    let requested_at = std::time::Instant::now();
    let mut state = CaptureState::default();
    state.begin_starting_at(requested_at);
    state.begin_recording(16_000, 1);
    state.mark_input_ready_at(requested_at + Duration::from_millis(18));
    state.append(&vec![0.5_f32; 24_000]);

    assert!(state.schedule_transcription_at(false, requested_at + Duration::from_millis(1_500)));
    let partial_generation = state.transcription_generation;
    state.apply_transcription_at(
        state.capture_id,
        partial_generation,
        false,
        Ok(vec![RawTranscriptSegment {
            text: "first words".into(),
            start_ms: 60,
            end_ms: 1_200,
        }]),
        requested_at + Duration::from_millis(1_725),
    );

    state.finish();
    assert!(state.schedule_transcription_at(true, requested_at + Duration::from_millis(2_000)));
    let final_generation = state.transcription_generation;
    state.apply_transcription_at(
        state.capture_id,
        final_generation,
        true,
        Ok(vec![RawTranscriptSegment {
            text: "final words".into(),
            start_ms: 60,
            end_ms: 1_200,
        }]),
        requested_at + Duration::from_millis(2_245),
    );

    let status = state.status();
    assert_eq!(status.latency.input_ready_ms, Some(18));
    assert_eq!(status.latency.first_transcript_ms, Some(1_725));
    assert_eq!(status.latency.final_transcript_ms, Some(245));
    assert_eq!(
        serde_json::to_value(&status).unwrap()["latency"],
        serde_json::json!({
            "inputReadyMs": 18,
            "firstTranscriptMs": 1_725,
            "finalTranscriptMs": 245,
        }),
    );
    assert_eq!(
        super::latency::bounded_milliseconds(Duration::from_millis(u64::MAX)),
        u32::MAX,
    );
}

#[test]
fn ignores_stale_latency_endpoints_and_clears_measurements_on_reset() {
    let requested_at = std::time::Instant::now();
    let mut state = CaptureState::default();
    state.begin_starting_at(requested_at);
    state.begin_recording(16_000, 1);
    state.mark_input_ready_at(requested_at + Duration::from_millis(9));
    state.apply_transcription_at(
        state.capture_id.wrapping_add(1),
        1,
        false,
        Ok(vec![RawTranscriptSegment {
            text: "stale words".into(),
            start_ms: 0,
            end_ms: 100,
        }]),
        requested_at + Duration::from_millis(400),
    );

    assert_eq!(state.status().latency.input_ready_ms, Some(9));
    assert_eq!(state.status().latency.first_transcript_ms, None);
    state.begin_starting_at(requested_at + Duration::from_secs(1));
    assert_eq!(state.status().latency, MicrophoneLatency::default());
    state.reset();
    assert_eq!(state.status().latency, MicrophoneLatency::default());
}

#[test]
fn encodes_captured_mono_pcm_as_bounded_wav_without_exposing_samples() {
    let mut state = CaptureState::default();
    state.begin_recording(16_000, 2);
    state.append(&[1.0_f32, 1.0, -1.0, -1.0, 0.5, 0.5]);
    state.finish();

    let audio = state
        .captured_audio()
        .expect("a stopped capture should encode");

    assert_eq!(audio.format, CapturedAudioFormat::Wav);
    assert_eq!(audio.sample_rate_hz, 16_000);
    assert_eq!(audio.duration_ms, 0);
    assert_eq!(&audio.bytes[..4], b"RIFF");
    assert_eq!(&audio.bytes[8..12], b"WAVE");
    assert_eq!(
        u16::from_le_bytes(audio.bytes[22..24].try_into().unwrap()),
        1
    );
    assert_eq!(
        u32::from_le_bytes(audio.bytes[24..28].try_into().unwrap()),
        16_000
    );
    assert_eq!(
        u16::from_le_bytes(audio.bytes[34..36].try_into().unwrap()),
        16
    );
    assert_eq!(audio.bytes.len(), 44 + 6);
}

#[test]
fn rejects_audio_snapshot_until_capture_is_stopped_and_non_empty() {
    let mut state = CaptureState::default();
    assert_eq!(state.captured_audio(), Err(CapturedAudioError::Unavailable));
    state.begin_recording(16_000, 1);
    state.append(&[0.25_f32]);
    assert_eq!(state.captured_audio(), Err(CapturedAudioError::Unavailable));
    state.finish();
    assert!(state.captured_audio().is_ok());
}

#[test]
fn downmixes_pcm_and_reports_only_bounded_metadata() {
    let mut state = CaptureState::default();
    state.begin_recording(1_000, 2);
    state.append(&vec![0.5_f32; 2_000]);

    let status = state.status();
    assert_eq!(status.phase, MicrophonePhase::Recording);
    assert_eq!(status.duration_ms, 1_000);
    assert_eq!(status.sample_rate_hz, Some(1_000));
    assert_eq!(status.channels, Some(2));
    assert_eq!(status.retained_byte_size, 4_000);
    assert_eq!(status.input_level, 0.5);
    assert_eq!(status.voice_activity, Some(VoiceActivity::Speech));
    assert_eq!(status.transcription_phase, TranscriptionPhase::Listening);
    assert!(status.transcript_segments.is_empty());
    assert_eq!(
        status.voice_segments,
        vec![VoiceSegment {
            activity: VoiceActivity::Speech,
            start_ms: 0,
            end_ms: 1_000,
        }]
    );
    let json = serde_json::to_value(status).unwrap();
    assert!(json.get("samples").is_none());
    assert!(json.get("device").is_none());
    assert!(json.get("path").is_none());
    assert!(json.get("threshold").is_none());
    let mut fields = json
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect::<Vec<_>>();
    fields.sort();
    assert_eq!(
        fields,
        [
            "channels",
            "durationMs",
            "endpointReason",
            "errorCode",
            "inputLevel",
            "latency",
            "maxDurationMs",
            "mode",
            "permission",
            "phase",
            "retainedByteSize",
            "sampleRateHz",
            "speechDetectionErrorCode",
            "transcriptSegments",
            "transcriptionErrorCode",
            "transcriptionPhase",
            "voiceActivity",
            "voiceSegments",
        ]
    );
}

#[test]
fn exposes_bounded_partial_and_final_transcript_segments_without_native_metadata() {
    let mut state = CaptureState::default();
    state.begin_recording(16_000, 1);
    state.apply_transcription(
        state.capture_id,
        7,
        false,
        Ok(vec![RawTranscriptSegment {
            text: format!("  hello {}  ", "world ".repeat(900)),
            start_ms: 120,
            end_ms: 820,
        }]),
    );

    let partial = state.status();
    assert_eq!(
        partial.transcription_phase,
        TranscriptionPhase::Transcribing
    );
    assert_eq!(partial.transcript_segments.len(), 1);
    assert!(!partial.transcript_segments[0].is_final);
    assert!(partial.transcript_segments[0].text.len() <= TRANSCRIPT_TEXT_LIMIT);

    state.apply_transcription(
        state.capture_id,
        8,
        true,
        Ok(vec![RawTranscriptSegment {
            text: " final words ".into(),
            start_ms: 100,
            end_ms: 900,
        }]),
    );
    let final_status = state.status();
    assert_eq!(final_status.transcription_phase, TranscriptionPhase::Ready);
    assert_eq!(final_status.transcript_segments[0].text, "final words");
    assert!(final_status.transcript_segments[0].is_final);
    assert!(!final_status.transcript_segments[0].is_corrected);

    let json = serde_json::to_value(final_status).unwrap();
    assert_eq!(json["transcriptSegments"][0]["isCorrected"], false);
    let json = json.to_string();
    assert!(!json.contains("model_path"));
    assert!(!json.contains("model_hash"));
    assert!(!json.contains("samples"));
    assert!(!json.contains("device"));
}

#[test]
fn corrects_only_final_ready_turns_with_bounded_session_text() {
    let mut state = CaptureState::default();
    state.begin_recording(16_000, 1);
    state.finish();
    state.apply_transcription(
        state.capture_id,
        1,
        true,
        Ok(vec![
            RawTranscriptSegment {
                text: "first draft".into(),
                start_ms: 100,
                end_ms: 700,
            },
            RawTranscriptSegment {
                text: "second draft".into(),
                start_ms: 900,
                end_ms: 1_500,
            },
        ]),
    );

    assert_eq!(
        state.correct_transcript(1, "  corrected second turn  "),
        Ok(())
    );
    let corrected = state.status();
    assert_eq!(corrected.transcript_segments[0].text, "first draft");
    assert!(!corrected.transcript_segments[0].is_corrected);
    assert_eq!(
        corrected.transcript_segments[1].text,
        "corrected second turn"
    );
    assert!(corrected.transcript_segments[1].is_corrected);
    assert_eq!(corrected.transcript_segments[1].start_ms, 900);
    assert_eq!(corrected.transcript_segments[1].end_ms, 1_500);

    let before_rejections = state.status();
    assert_eq!(
        state.correct_transcript(2, "missing turn"),
        Err(TranscriptCorrectionError::TurnUnavailable)
    );
    assert_eq!(
        state.correct_transcript(0, "   "),
        Err(TranscriptCorrectionError::InvalidText)
    );
    assert_eq!(
        state.correct_transcript(0, &"x".repeat(MAX_TRANSCRIPT_TURN_BYTES + 1)),
        Err(TranscriptCorrectionError::InvalidText)
    );
    assert_eq!(state.status(), before_rejections);

    state.reset();
    assert!(state.status().transcript_segments.is_empty());
    assert_eq!(state.status().transcription_phase, TranscriptionPhase::Idle);
}

#[test]
fn rejects_correction_that_would_exceed_the_aggregate_transcript_limit() {
    let mut state = CaptureState::default();
    state.begin_recording(16_000, 1);
    state.finish();
    state.apply_transcription(
        state.capture_id,
        1,
        true,
        Ok((0..8)
            .map(|index| RawTranscriptSegment {
                text: "x".repeat(500),
                start_ms: index * 600,
                end_ms: index * 600 + 500,
            })
            .collect()),
    );

    assert_eq!(
        state.correct_transcript(0, &"y".repeat(MAX_TRANSCRIPT_TURN_BYTES)),
        Err(TranscriptCorrectionError::InvalidText)
    );
    assert_eq!(state.status().transcript_segments[0].text.len(), 500);
}

#[test]
fn rejects_correction_until_final_transcription_is_ready() {
    let mut state = CaptureState::default();
    state.begin_recording(16_000, 1);
    state.apply_transcription(
        state.capture_id,
        1,
        false,
        Ok(vec![RawTranscriptSegment {
            text: "partial words".into(),
            start_ms: 0,
            end_ms: 400,
        }]),
    );

    assert_eq!(
        state.correct_transcript(0, "premature correction"),
        Err(TranscriptCorrectionError::TranscriptNotReady)
    );
    assert_eq!(state.status().transcript_segments[0].text, "partial words");
}

#[test]
fn ignores_stale_transcription_results_and_clears_transcript_on_discard() {
    let mut state = CaptureState::default();
    state.begin_recording(16_000, 1);
    state.apply_transcription(
        state.capture_id,
        2,
        false,
        Ok(vec![RawTranscriptSegment {
            text: "new result".into(),
            start_ms: 0,
            end_ms: 400,
        }]),
    );
    state.apply_transcription(
        state.capture_id,
        1,
        false,
        Ok(vec![RawTranscriptSegment {
            text: "stale result".into(),
            start_ms: 0,
            end_ms: 200,
        }]),
    );
    assert_eq!(state.status().transcript_segments[0].text, "new result");

    state.reset();
    assert_eq!(state.status().transcription_phase, TranscriptionPhase::Idle);
    assert!(state.status().transcript_segments.is_empty());
}

#[test]
fn detects_bounded_speech_and_silence_segments_with_hysteresis() {
    let mut state = CaptureState::default();
    state.begin_recording(1_000, 1);

    state.append(&[0.0_f32; 200]);
    state.append(&[0.2_f32; 300]);
    state.append(&[0.0_f32; 400]);

    let status = state.status();
    assert_eq!(status.voice_activity, Some(VoiceActivity::Silence));
    assert_eq!(
        status.voice_segments,
        vec![
            VoiceSegment {
                activity: VoiceActivity::Silence,
                start_ms: 0,
                end_ms: 200,
            },
            VoiceSegment {
                activity: VoiceActivity::Speech,
                start_ms: 200,
                end_ms: 500,
            },
            VoiceSegment {
                activity: VoiceActivity::Silence,
                start_ms: 500,
                end_ms: 900,
            },
        ]
    );
}

#[test]
fn ignores_short_level_spikes_and_speech_pauses() {
    let mut state = CaptureState::default();
    state.begin_recording(1_000, 1);

    state.append(&[0.0_f32; 200]);
    state.append(&[0.2_f32; 40]);
    state.append(&[0.0_f32; 200]);
    assert_eq!(state.status().voice_activity, Some(VoiceActivity::Silence));

    state.append(&[0.2_f32; 300]);
    state.append(&[0.0_f32; 100]);
    assert_eq!(state.status().voice_activity, Some(VoiceActivity::Speech));
}

#[test]
fn treats_non_finite_backend_samples_as_silence() {
    let mut state = CaptureState::default();
    state.begin_recording(1_000, 1);
    state.append(&[f32::NAN, f32::INFINITY, f32::NEG_INFINITY]);

    let status = state.status();
    assert_eq!(status.input_level, 0.0);
    assert_eq!(status.voice_activity, Some(VoiceActivity::Silence));
    assert_eq!(status.voice_segments[0].activity, VoiceActivity::Silence);
}

#[test]
fn bounds_activity_segments_for_the_full_capture_window() {
    let mut state = CaptureState::default();
    state.begin_recording(1_000, 1);
    for _ in 0..240 {
        state.append(&[0.2_f32; 60]);
        state.append(&[0.0_f32; 200]);
    }

    let status = state.status();
    assert_eq!(status.duration_ms, 60_000);
    assert!(status.voice_segments.len() <= MAX_VOICE_SEGMENTS);
    assert_eq!(status.voice_segments.last().unwrap().end_ms, 60_000);
}

#[test]
fn stops_at_the_shorter_duration_or_memory_limit() {
    let mut duration_limited = CaptureBuffer::with_limits(10, 1, Duration::from_secs(1), 1_024);
    duration_limited.append(&[0.25_f32; 20]);
    assert!(duration_limited.limit_reached());
    assert_eq!(duration_limited.duration_ms(), 1_000);

    let mut memory_limited = CaptureBuffer::with_limits(10, 1, Duration::from_secs(60), 16);
    memory_limited.append(&[0.25_f32; 20]);
    assert!(memory_limited.limit_reached());
    assert_eq!(memory_limited.retained_byte_size(), 16);
    assert_eq!(memory_limited.max_duration_ms(), 400);
}

#[test]
fn maps_permission_and_device_errors_without_backend_text() {
    assert_eq!(
        error_code(ErrorKind::PermissionDenied),
        MicrophoneErrorCode::PermissionDenied
    );
    assert_eq!(
        error_code(ErrorKind::DeviceNotAvailable),
        MicrophoneErrorCode::DeviceUnavailable
    );
    assert_eq!(
        error_code(ErrorKind::DeviceBusy),
        MicrophoneErrorCode::DeviceBusy
    );
    assert_eq!(
        error_code(ErrorKind::BackendError),
        MicrophoneErrorCode::CaptureFailed
    );
}

#[test]
fn discard_clears_every_retained_sample_and_permission_result() {
    let mut state = CaptureState::default();
    state.begin_recording(48_000, 1);
    state.append(&[0.5_f32; 64]);
    state.reset();

    assert_eq!(state.status(), MicrophoneController::default().status());
    assert!(state.status().voice_segments.is_empty());
}

/// 200 ms of deliberate speech at 16 kHz: enough frames to confirm the onset and a sustained speech run.
fn confirm_speech(state: &mut CaptureState) {
    state.append(&vec![0.5_f32; 3_200]);
}

/// One second of digital silence at 16 kHz: covers the release confirmation plus the hangover that follows the last
/// confirmed speech frame.
fn silence_hangover(state: &mut CaptureState) {
    state.append(&vec![0.0_f32; 16_000]);
}

fn partial_transcript(state: &mut CaptureState, generation: u64, text: &str, now: Instant) {
    state.apply_transcription_at(
        state.capture_id,
        generation,
        false,
        Ok(vec![RawTranscriptSegment {
            text: text.into(),
            start_ms: 0,
            end_ms: 100,
        }]),
        now,
    );
}

#[test]
fn conversation_capture_latches_terminal_punctuation_as_its_own_end_of_turn() {
    let now = Instant::now();
    let mut state = CaptureState::default();
    state.mode = MicrophoneMode::Conversation;
    state.begin_recording(16_000, 1);
    confirm_speech(&mut state);
    partial_transcript(&mut state, 1, "are you there?", now);
    assert_eq!(state.endpoint_finished(), None);

    silence_hangover(&mut state);

    assert_eq!(
        state.endpoint_finished(),
        Some(EndReason::TerminalPunctuation)
    );
    let status = state.status();
    assert_eq!(status.mode, MicrophoneMode::Conversation);
    assert_eq!(status.endpoint_reason, Some(EndReason::TerminalPunctuation));
}

#[test]
fn a_stable_partial_transcript_ends_the_turn_at_the_hangover() {
    let now = Instant::now();
    let mut state = CaptureState::default();
    state.mode = MicrophoneMode::Conversation;
    state.begin_recording(16_000, 1);
    confirm_speech(&mut state);
    partial_transcript(&mut state, 1, "hello there", now);
    partial_transcript(&mut state, 2, "hello there", now);

    silence_hangover(&mut state);

    assert_eq!(state.endpoint_finished(), Some(EndReason::StableTranscript));
}

#[test]
fn a_partial_that_arrives_late_on_the_wall_clock_does_not_end_the_turn() {
    let mut state = CaptureState::default();
    state.mode = MicrophoneMode::Conversation;
    state.begin_recording(16_000, 1);
    confirm_speech(&mut state);
    // Device startup and callback buffering put wall time well ahead of the audio timeline; that lag is not silence.
    partial_transcript(
        &mut state,
        1,
        "are you there?",
        Instant::now() + Duration::from_secs(5),
    );
    assert_eq!(state.endpoint_finished(), None);

    silence_hangover(&mut state);
    assert_eq!(
        state.endpoint_finished(),
        Some(EndReason::TerminalPunctuation)
    );
}

#[test]
fn push_to_talk_capture_never_ends_itself() {
    let now = Instant::now();
    let mut state = CaptureState::default();
    state.begin_recording(16_000, 1);
    confirm_speech(&mut state);
    partial_transcript(&mut state, 1, "are you there?", now);
    silence_hangover(&mut state);
    state.append(&vec![0.0_f32; 16_000]);

    assert_eq!(state.endpoint_finished(), None);
    assert_eq!(state.status().endpoint_reason, None);
    assert_eq!(state.status().mode, MicrophoneMode::PushToTalk);
}

#[test]
fn conversation_capture_schedules_partials_a_second_after_capture_starts() {
    let requested_at = Instant::now();

    let mut push_to_talk = CaptureState::default();
    push_to_talk.begin_starting_at(requested_at);
    push_to_talk.begin_recording(16_000, 1);
    push_to_talk.append(&vec![0.5_f32; 16_000]);
    // One second of audio is below push-to-talk's retained 1.5 s cadence.
    assert!(
        !push_to_talk.schedule_transcription_at(false, requested_at + Duration::from_millis(1_000))
    );
    push_to_talk.append(&vec![0.5_f32; 8_000]);
    assert!(
        push_to_talk.schedule_transcription_at(false, requested_at + Duration::from_millis(1_500))
    );

    let mut conversation = CaptureState::default();
    conversation.mode = MicrophoneMode::Conversation;
    conversation.begin_recording(16_000, 1);
    // Isolate the interval choice: onset anchoring is covered by its own test.
    conversation.first_speech_ms = Some(0);
    conversation.append(&vec![0.5_f32; 16_000]);
    assert!(
        conversation.schedule_transcription_at(false, requested_at + Duration::from_millis(1_000))
    );
}

#[test]
fn conversation_partials_are_anchored_to_the_first_confirmed_speech() {
    let mut state = CaptureState::default();
    state.mode = MicrophoneMode::Conversation;
    state.begin_recording(16_000, 1);
    assert_eq!(state.next_transcription_ms, 1_000);

    // 800 ms of silence followed by 300 ms of speech: the cadence must move to speech onset, not capture start.
    state.append(&vec![0.0_f32; 12_800]);
    state.append(&vec![0.5_f32; 4_800]);

    let onset = state.first_speech_ms.expect("speech onset was confirmed");
    assert!((800..=1_000).contains(&onset), "unexpected onset {onset}");
    assert_eq!(state.next_transcription_ms, onset + 1_000);

    // Push-to-talk never anchors; its cadence stays at capture-relative 1.5 s.
    let mut push_to_talk = CaptureState::default();
    push_to_talk.begin_recording(16_000, 1);
    push_to_talk.append(&vec![0.0_f32; 12_800]);
    push_to_talk.append(&vec![0.5_f32; 4_800]);
    assert_eq!(push_to_talk.first_speech_ms, None);
    assert_eq!(push_to_talk.next_transcription_ms, 1_500);
}

#[test]
fn silero_gate_holds_energy_silence_open_until_its_hold_expires() {
    use super::vad_gate::VadVerdict;
    use std::sync::{Arc, Mutex};

    let mut state = CaptureState::default();
    state.mode = MicrophoneMode::Conversation;
    state.begin_recording(16_000, 1);
    let capture_id = state.capture_id;
    state.vad_verdict = Some(Arc::new(Mutex::new(VadVerdict {
        capture_id,
        evaluated_at_ms: 1_000,
        last_speech_end_ms: Some(950),
    })));

    assert_eq!(
        state.gated_activity(VoiceActivity::Silence, 1_000),
        VoiceActivity::Speech
    );
    assert_eq!(
        state.gated_activity(VoiceActivity::Silence, 1_240),
        VoiceActivity::Speech
    );
    // The Silero segment ended 950 ms; after 300 ms the energy silence stands.
    assert_eq!(
        state.gated_activity(VoiceActivity::Silence, 1_250),
        VoiceActivity::Silence
    );

    // A stale verdict says nothing.
    state.vad_verdict = Some(Arc::new(Mutex::new(VadVerdict {
        capture_id,
        evaluated_at_ms: 100,
        last_speech_end_ms: Some(90),
    })));
    assert_eq!(
        state.gated_activity(VoiceActivity::Silence, 1_000),
        VoiceActivity::Silence
    );

    // Push-to-talk ignores the gate entirely.
    let mut push_to_talk = CaptureState::default();
    push_to_talk.begin_recording(16_000, 1);
    push_to_talk.vad_verdict = Some(Arc::new(Mutex::new(VadVerdict {
        capture_id: push_to_talk.capture_id,
        evaluated_at_ms: 1_000,
        last_speech_end_ms: Some(950),
    })));
    assert_eq!(
        push_to_talk.gated_activity(VoiceActivity::Silence, 1_000),
        VoiceActivity::Silence
    );
}

#[test]
fn vad_window_resamples_the_trailing_audio_to_sixteen_kilohertz() {
    let mut state = CaptureState::default();
    state.begin_recording(48_000, 1);
    state.append(&vec![0.5_f32; 48_000]);

    let (samples, window_end_ms) = state.vad_window(1_500).expect("a full second of capture");
    assert_eq!(window_end_ms, 1_000);
    assert_eq!(samples.len(), 16_000);
    assert!(samples.iter().all(|sample| (*sample - 0.5).abs() < 0.001));
}

#[test]
fn a_silero_load_failure_in_either_worker_reaches_the_status_and_outlives_the_capture() {
    let mut state = CaptureState::default();
    assert_eq!(state.status().speech_detection_error_code, None);
    state.recognizer_vad_error = Some(TranscriptionErrorCode::ModelIntegrity);
    // The gate loading fine must not hide the recognizer's failure, or the reverse.
    state.gate_vad_error = None;
    assert_eq!(
        state.status().speech_detection_error_code,
        Some(TranscriptionErrorCode::ModelIntegrity)
    );
    state.begin_starting();
    assert_eq!(
        state.status().speech_detection_error_code,
        Some(TranscriptionErrorCode::ModelIntegrity),
        "a new capture keeps the failure until a retried load succeeds"
    );
    state.recognizer_vad_error = None;
    state.gate_vad_error = Some(TranscriptionErrorCode::ModelUnavailable);
    assert_eq!(
        state.status().speech_detection_error_code,
        None,
        "push-to-talk has no gate, so a gate failure from an earlier conversation must not show"
    );
    state.mode = MicrophoneMode::Conversation;
    assert_eq!(
        state.status().speech_detection_error_code,
        Some(TranscriptionErrorCode::ModelUnavailable)
    );
}

#[test]
fn speech_late_in_an_oversized_callback_keeps_the_turn_open() {
    let mut state = CaptureState {
        mode: MicrophoneMode::Conversation,
        ..CaptureState::default()
    };
    state.begin_recording(16_000, 1);
    confirm_speech(&mut state);
    partial_transcript(&mut state, 1, "are you there?", Instant::now());
    // A stalled device delivers 1.9 s at once: a short pause, 1.2 s of speech, and the start of the next pause. Every
    // frame must reach the endpointer, or the end of that speech counts as silence and the next frame ends the turn.
    let mut burst = vec![0.0_f32; 6_400];
    burst.extend([0.5_f32; 19_200]);
    burst.extend([0.0_f32; 4_800]);
    state.append(&burst);
    state.append(&[0.0_f32; 320]);
    assert_eq!(state.endpoint_finished(), None);
    // The frame clock covers all the audio: 200 ms of speech, the burst and one more frame.
    assert_eq!(
        state.vad_frames_processed,
        (200 + 1_900 + 20) / u64::from(vad::FRAME_DURATION_MS)
    );

    silence_hangover(&mut state);
    assert_eq!(
        state.endpoint_finished(),
        Some(EndReason::TerminalPunctuation)
    );
}
