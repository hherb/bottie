//! Recognition job, resampling and failure-reporting tests, plus the ignored live model run.

use super::*;

#[test]
fn trims_to_speech_and_resamples_without_exposing_silence() {
    let activity = vec![
        VoiceSegment {
            activity: VoiceActivity::Silence,
            start_ms: 0,
            end_ms: 100,
        },
        VoiceSegment {
            activity: VoiceActivity::Speech,
            start_ms: 100,
            end_ms: 300,
        },
        VoiceSegment {
            activity: VoiceActivity::Silence,
            start_ms: 300,
            end_ms: 400,
        },
    ];
    let job = TranscriptionJob::from_capture(1, 1, false, &[0.5; 400], 1_000, &activity).unwrap();
    assert_eq!(job.samples.len(), 200);
    assert_eq!(job.offset_ms, 100);
    assert_eq!(job.end_ms, 300);
    assert_eq!(resample_linear(&job.samples, 1_000, 16_000).len(), 3_200);
}

#[test]
fn a_failed_silero_inference_recognizes_everything_and_is_reported() {
    let whole = SpeechWindow {
        start_ms: 0,
        end_ms: 900,
    };
    let part = SpeechWindow {
        start_ms: 100,
        end_ms: 300,
    };
    let failed = || {
        SpeechFailure::new(
            TranscriptionErrorCode::RecognitionFailed,
            "failed to compute VAD graph",
        )
    };
    let cases = [
        // Not loaded: the load failure was already reported and must not be cleared here.
        (None, Some(whole), None),
        (Some(Err(failed())), Some(whole), Some(Err(failed()))),
        // Any completed inference clears an earlier failure, whether or not it heard speech.
        (Some(Ok(Some(part))), Some(part), Some(Ok(()))),
        (Some(Ok(None)), None, Some(Ok(()))),
    ];
    for (detected, expected, expected_report) in cases {
        let mut report = None;
        let window = recognition_window(detected, whole, |outcome| report = Some(outcome));
        assert_eq!((window, report), (expected, expected_report));
    }
}

/// Plays back one scripted Silero load, Silero inference and recognition result.
struct ScriptedRecognizer {
    load: Option<Result<(), SpeechFailure>>,
    inference: Option<Result<(), SpeechFailure>>,
    recognition: Result<(), SpeechFailure>,
}

impl Recognizer for ScriptedRecognizer {
    fn prepare_vad(&self, _capture_id: u64) -> Option<Result<(), SpeechFailure>> {
        self.load.clone()
    }

    fn transcribe(
        &self,
        _job: &TranscriptionJob,
        report_vad: impl FnOnce(Result<(), SpeechFailure>),
    ) -> Result<Vec<RawTranscriptSegment>, SpeechFailure> {
        if let Some(outcome) = self.inference.clone() {
            report_vad(outcome);
        }
        self.recognition.clone().map(|()| Vec::new())
    }
}

#[test]
fn a_job_publishes_every_failure_code_and_records_its_cause() {
    use TranscriptionErrorCode::{ModelUnavailable, RecognitionFailed};
    let offline = || Err(SpeechFailure::new(ModelUnavailable, "host not found"));
    let broken = || Err(SpeechFailure::new(RecognitionFailed, "failed to decode"));
    // Silero load, Silero inference, recognition; then the two codes in the status and the recorded causes.
    let cases = [
        (
            Some(offline()),
            None,
            Ok(()),
            (Some(ModelUnavailable), None),
            vec!["host not found"],
        ),
        (
            None,
            Some(broken()),
            Ok(()),
            (Some(RecognitionFailed), None),
            vec!["failed to decode"],
        ),
        // A working inference clears an earlier failure.
        (
            Some(offline()),
            Some(Ok(())),
            Ok(()),
            (None, None),
            vec!["host not found"],
        ),
        (
            None,
            None,
            broken(),
            (None, Some(RecognitionFailed)),
            vec!["failed to decode"],
        ),
    ];
    for (load, inference, recognition, codes, causes) in cases {
        let diagnostics = Diagnostics::default();
        let shared = Arc::new(Mutex::new(CaptureState::default()));
        let job = TranscriptionJob {
            capture_id: lock(&shared).capture_id,
            generation: 1,
            is_final: true,
            samples: vec![0.0; 160],
            sample_rate_hz: TARGET_SAMPLE_RATE_HZ,
            offset_ms: 0,
            end_ms: 10,
        };
        let recognizer = ScriptedRecognizer {
            load,
            inference,
            recognition,
        };
        process_job(
            &shared,
            &RecognitionLogs::new(diagnostics.clone()),
            &recognizer,
            &job,
        );
        let state = lock(&shared);
        assert_eq!(
            (state.recognizer_vad_error, state.transcription_error_code),
            codes
        );
        let recorded: Vec<_> = tauri::async_runtime::block_on(diagnostics.lock())
            .iter()
            .filter_map(|entry| entry.detail.clone())
            .collect();
        assert_eq!(recorded, causes);
    }
}

#[test]
#[ignore = "downloads and executes Bottie's pinned local speech model"]
fn live_pinned_model_loads_and_runs_a_bounded_native_snapshot() {
    let cache = std::env::temp_dir().join("bottie-live-speech-model");
    let transcriber = WhisperTranscriber::load(&cache).expect("pinned model should load");
    let sample_count = TARGET_SAMPLE_RATE_HZ as usize * 5;
    let samples = (0..sample_count)
        .map(|index| {
            let phase = index as f32 * 440.0 * std::f32::consts::TAU / TARGET_SAMPLE_RATE_HZ as f32;
            phase.sin() * 0.1
        })
        .collect();
    let job = TranscriptionJob {
        capture_id: 1,
        generation: 1,
        is_final: true,
        samples,
        sample_rate_hz: TARGET_SAMPLE_RATE_HZ,
        offset_ms: 0,
        end_ms: 5_000,
    };
    assert_eq!(
        transcriber.prepare_vad(job.capture_id),
        Some(Ok(())),
        "the pinned Silero model should load"
    );
    let result = transcriber
        .transcribe(&job, |outcome| assert_eq!(outcome, Ok(())))
        .expect("local inference should complete");
    assert!(result.iter().all(|segment| segment.end_ms <= job.end_ms));
}
