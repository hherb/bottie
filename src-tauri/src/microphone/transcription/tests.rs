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

const RECOGNITION: &str = "Speech recognition failed";
const VAD: &str = "Silence filter failed: recordings are recognized unfiltered";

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

/// One silent final job of the current capture.
fn silent_job(shared: &Mutex<CaptureState>) -> TranscriptionJob {
    TranscriptionJob {
        capture_id: lock(shared).capture_id,
        generation: 1,
        is_final: true,
        samples: vec![0.0; 160],
        sample_rate_hz: TARGET_SAMPLE_RATE_HZ,
        offset_ms: 0,
        end_ms: 10,
    }
}

/// The headline and cause of every recorded diagnostic.
fn recorded(diagnostics: &Diagnostics) -> Vec<(String, String)> {
    tauri::async_runtime::block_on(diagnostics.lock())
        .iter()
        .map(|entry| {
            (
                entry.event.clone(),
                entry.detail.clone().unwrap_or_default(),
            )
        })
        .collect()
}

fn entry(event: &str, cause: &str) -> (String, String) {
    (event.to_owned(), cause.to_owned())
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
            entry(VAD, "host not found"),
        ),
        (
            None,
            Some(broken()),
            Ok(()),
            (Some(RecognitionFailed), None),
            entry(VAD, "failed to decode"),
        ),
        // A working inference clears an earlier failure.
        (
            Some(offline()),
            Some(Ok(())),
            Ok(()),
            (None, None),
            entry(VAD, "host not found"),
        ),
        (
            None,
            None,
            broken(),
            (None, Some(RecognitionFailed)),
            entry(RECOGNITION, "failed to decode"),
        ),
    ];
    for (load, inference, recognition, codes, expected) in cases {
        let diagnostics = Diagnostics::default();
        let shared = Arc::new(Mutex::new(CaptureState::default()));
        let job = silent_job(&shared);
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
        assert_eq!(recorded(&diagnostics), [expected]);
    }
}

/// Wakes the worker once for one silent job and returns what it recorded.
fn run_worker_once<R: Recognizer>(
    shared: &Arc<Mutex<CaptureState>>,
    load: impl Fn() -> Result<R, SpeechFailure>,
) -> Vec<(String, String)> {
    let diagnostics = Diagnostics::default();
    lock(shared).pending_transcription = Some(silent_job(shared));
    let (wake, receiver) = sync_channel(1);
    wake.send(()).unwrap();
    drop(wake);
    run_worker(
        &receiver,
        shared,
        &RecognitionLogs::new(diagnostics.clone()),
        load,
    );
    recorded(&diagnostics)
}

#[test]
fn a_failed_model_load_reaches_the_status_and_the_diagnostics() {
    let shared = Arc::new(Mutex::new(CaptureState::default()));
    // A file where the cache folder belongs fails the real load before any download.
    let blocked = std::env::temp_dir().join(format!("bottie-no-cache-{}", std::process::id()));
    std::fs::write(&blocked, b"").unwrap();
    let recorded = run_worker_once(&shared, || WhisperTranscriber::load(&blocked));
    std::fs::remove_file(&blocked).unwrap();

    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].0, RECOGNITION);
    assert!(
        recorded[0].1.starts_with("create model cache: "),
        "{recorded:?}"
    );
    let state = lock(&shared);
    assert_eq!(state.transcription_phase, TranscriptionPhase::Error);
    assert_eq!(
        state.transcription_error_code,
        Some(TranscriptionErrorCode::ModelUnavailable)
    );
}

#[test]
fn a_load_failure_is_recorded_even_when_its_capture_was_discarded() {
    let shared = Arc::new(Mutex::new(CaptureState::default()));
    let recorded = run_worker_once(&shared, || {
        lock(&shared).pending_transcription = None;
        Err::<ScriptedRecognizer, _>(SpeechFailure::new(
            TranscriptionErrorCode::ModelUnavailable,
            "host not found",
        ))
    });
    assert_eq!(recorded, [entry(RECOGNITION, "host not found")]);
    assert_eq!(lock(&shared).transcription_error_code, None);
}

/// Panics on its first job, quoting what was said, and queues a second one.
struct PanickingRecognizer<'a> {
    shared: &'a Mutex<CaptureState>,
    broken: std::cell::Cell<bool>,
}

impl Recognizer for PanickingRecognizer<'_> {
    fn prepare_vad(&self, _capture_id: u64) -> Option<Result<(), SpeechFailure>> {
        None
    }

    fn transcribe(
        &self,
        _job: &TranscriptionJob,
        _report_vad: impl FnOnce(Result<(), SpeechFailure>),
    ) -> Result<Vec<RawTranscriptSegment>, SpeechFailure> {
        if self.broken.take() {
            lock(self.shared).pending_transcription = Some(silent_job(self.shared));
            panic!("private words");
        }
        Ok(Vec::new())
    }
}

#[test]
fn a_panicking_recognizer_is_reported_without_its_message_and_replaced() {
    let shared = Arc::new(Mutex::new(CaptureState::default()));
    let loads = std::cell::Cell::new(0);
    let recorded = run_worker_once(&shared, || {
        loads.set(loads.get() + 1);
        Ok(PanickingRecognizer {
            shared: &shared,
            broken: (loads.get() == 1).into(),
        })
    });
    assert_eq!(recorded, [entry(RECOGNITION, "the recognizer panicked")]);
    assert_eq!(loads.get(), 2);
    // The second job ran on the fresh model and cleared the error.
    let state = lock(&shared);
    assert_eq!(state.transcription_phase, TranscriptionPhase::Ready);
    assert_eq!(state.transcription_error_code, None);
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
