//! Bounded local streaming speech recognition over session-only native PCM.

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, SyncSender, sync_channel},
    },
    thread,
};

use serde::Serialize;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

use crate::diagnostics::Diagnostics;

use super::{
    CaptureState, VoiceActivity, VoiceSegment,
    failure::{FailureLog, SpeechFailure, catch_panic, io_cause},
    lock,
    native_log::native_call,
    pinned_assets::prepare_pinned_model,
    vad_silero::{LoadPerCapture, SileroVad, SpeechWindow, lock_vad, speech_sample_bounds},
};

/// Push-to-talk keeps the original cadence; the text is only used after the user stops capture.
pub(super) const TRANSCRIPTION_INTERVAL_MS: u64 = 1_500;
/// Conversation mode wants the stability gates earlier, so a partial arrives about a second after speech onset.
pub(super) const CONVERSATION_TRANSCRIPTION_INTERVAL_MS: u64 = 1_000;
pub(super) const TARGET_SAMPLE_RATE_HZ: u32 = 16_000;
const MODEL_RUNTIME_THREADS: i32 = 2;
pub(super) const MAX_TRANSCRIPT_SEGMENTS: usize = 32;
pub(super) const MAX_TRANSCRIPT_TEXT_BYTES: usize = 4_000;

/// Path-free lifecycle for local speech recognition.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum TranscriptionPhase {
    /// No capture or recognition work exists.
    #[default]
    Idle,
    /// Capture is active but no bounded speech window is ready yet.
    Listening,
    /// The fixed local model is being verified or prepared after explicit capture.
    PreparingModel,
    /// A bounded native snapshot is currently being recognized.
    Transcribing,
    /// The stopped capture has a final bounded transcript, which may be empty.
    Ready,
    /// Local recognition failed with one stable redacted category.
    Error,
}

/// Stable local-recognition failure without cache, runtime, or model details.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum TranscriptionErrorCode {
    /// The pinned model could not be obtained from or opened in the app-owned cache.
    ModelUnavailable,
    /// Cached model bytes did not match Bottie's immutable release contract.
    ModelIntegrity,
    /// The local inference runtime could not recognize the bounded PCM snapshot.
    RecognitionFailed,
}

/// One bounded path-free transcript range returned to the WebView.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TranscriptSegment {
    pub(super) text: String,
    pub(super) start_ms: u64,
    pub(super) end_ms: u64,
    pub(super) is_final: bool,
    /// Whether the user replaced this final turn during the current process session.
    pub(super) is_corrected: bool,
}

/// Untrusted raw recognizer output before text and range limits are applied.
pub(super) struct RawTranscriptSegment {
    pub(super) text: String,
    pub(super) start_ms: u64,
    pub(super) end_ms: u64,
}

/// One replaceable native-only recognition snapshot.
pub(super) struct TranscriptionJob {
    capture_id: u64,
    generation: u64,
    is_final: bool,
    samples: Vec<f32>,
    sample_rate_hz: u32,
    offset_ms: u64,
    end_ms: u64,
}

impl TranscriptionJob {
    /// Copies only the speech-containing PCM window for one bounded worker pass.
    pub(super) fn from_capture(
        capture_id: u64,
        generation: u64,
        is_final: bool,
        samples: &[f32],
        sample_rate_hz: u32,
        activity: &[VoiceSegment],
    ) -> Option<Self> {
        let (start_ms, end_ms) = speech_window(activity)?;
        let start_sample = milliseconds_to_samples(start_ms, sample_rate_hz).min(samples.len());
        let end_sample = milliseconds_to_samples(end_ms, sample_rate_hz).min(samples.len());
        (start_sample < end_sample).then(|| Self {
            capture_id,
            generation,
            is_final,
            samples: samples[start_sample..end_sample].to_vec(),
            sample_rate_hz,
            offset_ms: start_ms,
            end_ms,
        })
    }

    /// Returns the monotonic job generation for coalescing and stale-result rejection.
    pub(super) fn generation(&self) -> u64 {
        self.generation
    }
}

/// Cheap wake handle for the one model-owning native recognition thread.
pub(super) struct TranscriptionWorker {
    wake: SyncSender<()>,
}

impl TranscriptionWorker {
    /// Starts a worker that remains idle and model-free until explicit capture produces speech.
    pub(super) fn start(
        model_cache_path: PathBuf,
        shared: Arc<Mutex<CaptureState>>,
        diagnostics: Diagnostics,
    ) -> Self {
        let (wake, receiver) = sync_channel(1);
        let logs = RecognitionLogs::new(diagnostics);
        thread::Builder::new()
            .name("bottie-speech-recognition".into())
            .spawn(move || {
                run_worker(&receiver, &shared, &logs, || {
                    WhisperTranscriber::load(&model_cache_path)
                })
            })
            .expect("the native speech-recognition worker should start");
        Self { wake }
    }

    /// Returns a bounded non-blocking wake sender for the audio owner.
    pub(super) fn wake_handle(&self) -> SyncSender<()> {
        self.wake.clone()
    }
}

/// Recognizes pending jobs until every wake handle is gone. `load` is Whisper's; tests pass their own.
///
/// Nothing restarts this worker, so a panic must not end it: every later capture would wait for a model forever.
fn run_worker<R: Recognizer>(
    receiver: &Receiver<()>,
    shared: &Arc<Mutex<CaptureState>>,
    logs: &RecognitionLogs,
    load: impl Fn() -> Result<R, SpeechFailure>,
) {
    let mut recognizer = None;
    while receiver.recv().is_ok() {
        loop {
            let pending = lock(shared)
                .pending_transcription
                .as_ref()
                .map(|job| job.capture_id);
            let Some(capture_id) = pending else {
                break;
            };
            if recognizer.is_none() {
                match catch_panic(&load).and_then(|loaded| loaded) {
                    Ok(loaded) => recognizer = Some(loaded),
                    Err(failure) => {
                        let job = { lock(shared).take_pending_transcription() };
                        match job {
                            Some(job) => finish_job(shared, logs, &job, Err(failure)),
                            // The capture was discarded while the model loaded. The cause still counts.
                            None => logs.recognition.report::<()>(capture_id, &Err(failure)),
                        }
                        break;
                    }
                }
            }
            let job = { lock(shared).take_pending_transcription() };
            let (Some(loaded), Some(job)) = (&recognizer, job) else {
                break;
            };
            if catch_panic(|| process_job(shared, logs, loaded, &job)).is_err() {
                recognizer = None;
                // Not the panic's own message: it could quote the transcript.
                let failure = SpeechFailure::new(
                    TranscriptionErrorCode::RecognitionFailed,
                    "the recognizer panicked",
                );
                finish_job(shared, logs, &job, Err(failure));
            }
        }
    }
}

/// Where the recognition worker records why Whisper or its Silero filter failed.
struct RecognitionLogs {
    recognition: FailureLog,
    vad: FailureLog,
}

impl RecognitionLogs {
    fn new(diagnostics: Diagnostics) -> Self {
        Self {
            recognition: FailureLog::new(diagnostics.clone(), "error", "Speech recognition failed"),
            vad: FailureLog::new(
                diagnostics,
                "warn",
                "Silence filter failed: recordings are recognized unfiltered",
            ),
        }
    }
}

/// What [`process_job`] needs from a recognizer, so tests can script results without a model.
trait Recognizer {
    /// Loads Silero for this capture if it is missing; returns the attempt's result only when one was made.
    fn prepare_vad(&self, capture_id: u64) -> Option<Result<(), SpeechFailure>>;

    /// Recognizes one snapshot. `report_vad` receives the result of the Silero inference, if one ran.
    fn transcribe(
        &self,
        job: &TranscriptionJob,
        report_vad: impl FnOnce(Result<(), SpeechFailure>),
    ) -> Result<Vec<RawTranscriptSegment>, SpeechFailure>;
}

struct WhisperTranscriber {
    context: WhisperContext,
    /// Silero is an enhancement: when its asset is unavailable, recognition still runs over the whole snapshot. It
    /// loads on the first job and a failed load is retried on the next capture ([`LoadPerCapture`]).
    vad: Mutex<LoadPerCapture<SileroVad>>,
    cache_dir: PathBuf,
}

impl WhisperTranscriber {
    fn load(cache_dir: &PathBuf) -> Result<Self, SpeechFailure> {
        std::fs::create_dir_all(cache_dir).map_err(|error| {
            SpeechFailure::new(
                TranscriptionErrorCode::ModelUnavailable,
                format!("create model cache: {}", io_cause(&error)),
            )
        })?;
        let model_path = prepare_pinned_model(cache_dir)?;
        let context = native_call(|| {
            WhisperContext::new_with_params(model_path, WhisperContextParameters::default())
        })?;
        Ok(Self {
            context,
            vad: Mutex::new(LoadPerCapture::default()),
            cache_dir: cache_dir.clone(),
        })
    }
}

impl Recognizer for WhisperTranscriber {
    fn prepare_vad(&self, capture_id: u64) -> Option<Result<(), SpeechFailure>> {
        lock_vad(&self.vad).ensure(capture_id, || SileroVad::load(&self.cache_dir))
    }

    fn transcribe(
        &self,
        job: &TranscriptionJob,
        report_vad: impl FnOnce(Result<(), SpeechFailure>),
    ) -> Result<Vec<RawTranscriptSegment>, SpeechFailure> {
        let audio = resample_linear(&job.samples, job.sample_rate_hz, TARGET_SAMPLE_RATE_HZ);
        // Silero decides whether this window contains speech at all and where it starts and ends, so a noisy or empty
        // snapshot becomes an honest empty transcript instead of a Whisper hallucination. Without its asset, or when its
        // inference fails, the whole snapshot is recognized: that keeps offline push-to-talk working and never turns a
        // VAD failure into "nothing was said".
        let whole_snapshot = SpeechWindow {
            start_ms: 0,
            end_ms: u64::try_from(audio.len())
                .unwrap_or(u64::MAX)
                .saturating_mul(1_000)
                / u64::from(TARGET_SAMPLE_RATE_HZ),
        };
        let detected = lock_vad(&self.vad)
            .value()
            .map(|vad| vad.speech_window(&audio));
        let Some(window) = recognition_window(detected, whole_snapshot, report_vad) else {
            return Ok(Vec::new());
        };
        let Some((start_sample, end_sample)) =
            speech_sample_bounds(audio.len(), TARGET_SAMPLE_RATE_HZ, window)
        else {
            return Ok(Vec::new());
        };
        let audio = &audio[start_sample..end_sample];
        let window_offset_ms = job.offset_ms.saturating_add(window.start_ms);
        let mut state = native_call(|| self.context.create_state())?;
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_language(None);
        params.set_translate(false);
        params.set_no_context(true);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        params.set_n_threads(MODEL_RUNTIME_THREADS);
        native_call(|| state.full(params, audio))?;
        Ok(state
            .as_iter()
            .filter_map(|segment| {
                let start_ms = window_offset_ms
                    .saturating_add(timestamp_to_milliseconds(segment.start_timestamp()))
                    .min(job.end_ms);
                let end_ms = window_offset_ms
                    .saturating_add(timestamp_to_milliseconds(segment.end_timestamp()))
                    .min(job.end_ms);
                (end_ms >= start_ms).then(|| RawTranscriptSegment {
                    text: segment.to_string(),
                    start_ms,
                    end_ms,
                })
            })
            .collect())
    }
}

fn process_job(
    shared: &Arc<Mutex<CaptureState>>,
    logs: &RecognitionLogs,
    recognizer: &impl Recognizer,
    job: &TranscriptionJob,
) {
    let report_vad = |outcome: Result<(), SpeechFailure>| {
        logs.vad.report(job.capture_id, &outcome);
        lock(shared).recognizer_vad_error = outcome.err().map(|failure| failure.code);
    };
    if let Some(load) = recognizer.prepare_vad(job.capture_id) {
        report_vad(load);
    }
    lock(shared).mark_transcribing(job.capture_id, job.generation);
    let result = recognizer.transcribe(job, report_vad);
    finish_job(shared, logs, job, result);
}

/// Records a recognition result's cause, then hands the result with its stable code to the capture state.
fn finish_job(
    shared: &Arc<Mutex<CaptureState>>,
    logs: &RecognitionLogs,
    job: &TranscriptionJob,
    result: Result<Vec<RawTranscriptSegment>, SpeechFailure>,
) {
    logs.recognition.report(job.capture_id, &result);
    lock(shared).apply_transcription(
        job.capture_id,
        job.generation,
        job.is_final,
        result.map_err(|failure| failure.code),
    );
}

/// Picks the part of a snapshot to recognize, or `None` when Silero heard no speech in it.
///
/// `detected` is `None` while Silero is not loaded; nothing is reported then, so the load failure stays visible.
fn recognition_window(
    detected: Option<Result<Option<SpeechWindow>, SpeechFailure>>,
    whole_snapshot: SpeechWindow,
    report_vad: impl FnOnce(Result<(), SpeechFailure>),
) -> Option<SpeechWindow> {
    let (window, outcome) = match detected {
        None => return Some(whole_snapshot),
        Some(Ok(window)) => (window, Ok(())),
        Some(Err(failure)) => (Some(whole_snapshot), Err(failure)),
    };
    report_vad(outcome);
    window
}

/// Applies strict text, count, ordering, and timing limits to untrusted recognizer output.
pub(super) fn bounded_segments(
    segments: Vec<RawTranscriptSegment>,
    is_final: bool,
) -> Vec<TranscriptSegment> {
    let mut remaining = MAX_TRANSCRIPT_TEXT_BYTES;
    segments
        .into_iter()
        .filter_map(|segment| {
            let text = truncate_utf8(
                segment.text.trim(),
                remaining.min(super::MAX_TRANSCRIPT_TURN_BYTES),
            );
            remaining = remaining.saturating_sub(text.len());
            (!text.is_empty() && segment.end_ms >= segment.start_ms).then_some(TranscriptSegment {
                text,
                start_ms: segment.start_ms,
                end_ms: segment.end_ms,
                is_final,
                is_corrected: false,
            })
        })
        .take(MAX_TRANSCRIPT_SEGMENTS)
        .collect()
}

fn speech_window(activity: &[VoiceSegment]) -> Option<(u64, u64)> {
    let mut speech = activity
        .iter()
        .filter(|segment| segment.activity == VoiceActivity::Speech);
    let first = speech.next()?;
    let end_ms = speech.fold(first.end_ms, |end, segment| end.max(segment.end_ms));
    Some((first.start_ms, end_ms))
}

pub(super) fn resample_linear(
    samples: &[f32],
    source_rate_hz: u32,
    target_rate_hz: u32,
) -> Vec<f32> {
    if samples.is_empty() || source_rate_hz == 0 || target_rate_hz == 0 {
        return Vec::new();
    }
    if source_rate_hz == target_rate_hz {
        return samples.to_vec();
    }
    let output_len = samples
        .len()
        .saturating_mul(target_rate_hz as usize)
        .saturating_div(source_rate_hz as usize);
    (0..output_len)
        .map(|index| {
            let source_position =
                index as f64 * f64::from(source_rate_hz) / f64::from(target_rate_hz);
            let lower = source_position.floor() as usize;
            let upper = lower.saturating_add(1).min(samples.len() - 1);
            let fraction = (source_position - lower as f64) as f32;
            samples[lower] + (samples[upper] - samples[lower]) * fraction
        })
        .collect()
}

fn truncate_utf8(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_owned();
    }
    let mut end = max_bytes;
    while !value.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    value[..end].to_owned()
}

fn milliseconds_to_samples(milliseconds: u64, sample_rate_hz: u32) -> usize {
    usize::try_from(
        milliseconds
            .saturating_mul(u64::from(sample_rate_hz))
            .saturating_div(1_000),
    )
    .unwrap_or(usize::MAX)
}

fn timestamp_to_milliseconds(timestamp: i64) -> u64 {
    u64::try_from(timestamp).unwrap_or(0).saturating_mul(10)
}

#[cfg(test)]
mod tests;
