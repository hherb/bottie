//! Silero voice activity detection over the pinned whisper.cpp VAD ggml asset.
//!
//! The recognizer uses this module to decide whether a bounded snapshot contains speech at all and which part of it
//! does, so silence and room noise become an honest empty transcript instead of a Whisper hallucination. The model is
//! verified through the same pinned-release gate as the recognition checkpoint.

use std::{
    path::PathBuf,
    sync::{Mutex, MutexGuard},
};

use whisper_rs::{WhisperVadContext, WhisperVadContextParams, WhisperVadParams};

use super::{
    failure::SpeechFailure,
    native_log::{native_call, strict_native_call},
    pinned_assets::prepare_pinned_vad_model,
};

const VAD_RUNTIME_THREADS: i32 = 1;
const VAD_THRESHOLD: f32 = 0.5;
/// Shortest run the model will call speech; filters clicks and single-frame noise.
const MIN_SPEECH_MS: i32 = 250;
/// Silence this long ends a speech segment inside the window.
const MIN_SILENCE_MS: i32 = 300;
/// Trimming uses the segment edges exactly; the turn detector owns conversational padding.
const SPEECH_PAD_MS: i32 = 0;
/// The model needs more than one frame; shorter snapshots are treated as empty.
const MIN_WINDOW_SAMPLES: usize = 512;

/// The span of a recognizer snapshot that contains speech, in milliseconds from its start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct SpeechWindow {
    pub(super) start_ms: u64,
    pub(super) end_ms: u64,
}

/// One Silero VAD context; inference is serialized by the caller's mutex.
pub(super) struct SileroVad {
    context: WhisperVadContext,
}

impl SileroVad {
    /// Loads the pinned VAD model from Bottie's app-owned cache.
    pub(super) fn load(cache_dir: &PathBuf) -> Result<Self, SpeechFailure> {
        let model_path = prepare_pinned_vad_model(cache_dir)?;
        let mut params = WhisperVadContextParams::default();
        params.set_n_threads(VAD_RUNTIME_THREADS);
        params.set_use_gpu(false);
        let context =
            native_call(|| WhisperVadContext::new(model_path.to_string_lossy().as_ref(), params))?;
        Ok(Self { context })
    }

    /// Returns the speech span of one 16 kHz snapshot, `None` when it contains no speech, or `Err` when inference
    /// failed, which must never be mistaken for silence.
    ///
    /// whisper.cpp logs an error but still reports success when computing a chunk fails, hence the strict call: the
    /// segments would be built from leftover probabilities.
    pub(super) fn speech_window(
        &mut self,
        samples_16k: &[f32],
    ) -> Result<Option<SpeechWindow>, SpeechFailure> {
        if samples_16k.len() < MIN_WINDOW_SAMPLES {
            return Ok(None);
        }
        let mut params = WhisperVadParams::default();
        params.set_threshold(VAD_THRESHOLD);
        params.set_min_speech_duration(MIN_SPEECH_MS);
        params.set_min_silence_duration(MIN_SILENCE_MS);
        params.set_speech_pad(SPEECH_PAD_MS);
        let segments =
            strict_native_call(|| self.context.segments_from_samples(params, samples_16k))?;
        Ok(merge_segments(segments.into_iter().map(|segment| {
            (f64::from(segment.start), f64::from(segment.end))
        })))
    }
}

/// Locks the VAD context, recovering from a poisoned lock instead of losing recognition silently.
pub(super) fn lock_vad<T>(vad: &Mutex<T>) -> MutexGuard<'_, T> {
    vad.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// An optional model whose failed load is retried once per capture instead of never.
///
/// Silero is an enhancement, so a failed load (a one-off download error, or a cached file that fails its integrity
/// check) must not disable it for the whole process. Each new capture gets one more attempt; repeated calls within the
/// same capture never retry, so a failing download is not hammered from a per-window loop.
pub(super) struct LoadPerCapture<T> {
    value: Option<T>,
    attempted_for: Option<u64>,
}

impl<T> Default for LoadPerCapture<T> {
    fn default() -> Self {
        Self {
            value: None,
            attempted_for: None,
        }
    }
}

impl<T> LoadPerCapture<T> {
    /// Loads the value if it is missing and this capture has not tried yet. Returns the attempt's result only when an
    /// attempt was made, so the caller can report a failure (or clear an earlier one) exactly once per capture.
    pub(super) fn ensure(
        &mut self,
        capture_id: u64,
        load: impl FnOnce() -> Result<T, SpeechFailure>,
    ) -> Option<Result<(), SpeechFailure>> {
        if self.value.is_some() || self.attempted_for == Some(capture_id) {
            return None;
        }
        self.attempted_for = Some(capture_id);
        Some(load().map(|value| {
            self.value = Some(value);
        }))
    }

    /// Drops a value that may be damaged. It loads again at most once in the current capture.
    pub(super) fn unload(&mut self) {
        self.value = None;
    }

    /// The loaded value, if any attempt has succeeded.
    pub(super) fn value(&mut self) -> Option<&mut T> {
        self.value.as_mut()
    }
}

/// Joins every detected segment into the single span a recognizer should transcribe.
fn merge_segments(segments: impl Iterator<Item = (f64, f64)>) -> Option<SpeechWindow> {
    let mut first: Option<u64> = None;
    let mut last = 0_u64;
    for (start, end) in segments {
        if !start.is_finite() || !end.is_finite() || end <= start {
            continue;
        }
        // whisper.cpp reports VAD segment timestamps in centiseconds.
        let start_ms = centiseconds_to_milliseconds(start);
        let end_ms = centiseconds_to_milliseconds(end);
        first = Some(first.map_or(start_ms, |current| current.min(start_ms)));
        last = last.max(end_ms);
    }
    let start_ms = first?;
    (last > start_ms).then_some(SpeechWindow {
        start_ms,
        end_ms: last,
    })
}

/// Converts a sample index range for one millisecond window at an arbitrary rate.
pub(super) fn speech_sample_bounds(
    total_samples: usize,
    sample_rate_hz: u32,
    window: SpeechWindow,
) -> Option<(usize, usize)> {
    let rate = u64::from(sample_rate_hz.max(1));
    let start = window.start_ms.saturating_mul(rate) / 1_000;
    let end = window.end_ms.saturating_mul(rate) / 1_000;
    let start = usize::try_from(start).ok()?.min(total_samples);
    let end = usize::try_from(end).ok()?.min(total_samples);
    (end > start).then_some((start, end))
}

fn centiseconds_to_milliseconds(value: f64) -> u64 {
    (value.max(0.0) * 10.0).round() as u64
}

#[cfg(test)]
mod tests {
    use super::{super::transcription::TranscriptionErrorCode, *};

    #[test]
    fn a_failed_load_is_retried_once_per_new_capture() {
        let mut model = LoadPerCapture::<u8>::default();
        let mut attempts = 0;
        let failing = |attempts: &mut i32| {
            *attempts += 1;
            Err(SpeechFailure::new(
                TranscriptionErrorCode::ModelIntegrity,
                "bad bytes",
            ))
        };
        assert_eq!(
            model.ensure(1, || failing(&mut attempts)),
            Some(failing(&mut 0).map(|_| ()))
        );
        // The same capture never retries, so a per-window caller cannot hammer a failing download.
        assert_eq!(model.ensure(1, || failing(&mut attempts)), None);
        assert_eq!(attempts, 1);
        assert!(model.value().is_none());
        // The next capture tries again, and a success is reported once and then kept.
        assert_eq!(model.ensure(2, || Ok(7)), Some(Ok(())));
        assert_eq!(model.value(), Some(&mut 7));
        assert_eq!(
            model.ensure(3, || panic!("a loaded model is not reloaded")),
            None
        );
    }

    #[test]
    fn merges_segments_into_one_contiguous_span() {
        assert_eq!(
            merge_segments([(0.0, 12.0), (12.0, 25.0), (40.0, 50.0)].into_iter()),
            Some(SpeechWindow {
                start_ms: 0,
                end_ms: 500
            })
        );
    }

    #[test]
    fn ignores_empty_or_non_finite_segments() {
        assert_eq!(merge_segments(std::iter::empty()), None);
        assert_eq!(
            merge_segments([(10.0, 10.0), (f64::NAN, 5.0)].into_iter()),
            None
        );
    }

    #[test]
    fn converts_a_window_to_a_clamped_sample_range() {
        let window = SpeechWindow {
            start_ms: 100,
            end_ms: 500,
        };
        assert_eq!(
            speech_sample_bounds(16_000, 16_000, window),
            Some((1_600, 8_000))
        );
        // A window beyond the snapshot clamps to its end and can become empty.
        assert_eq!(
            speech_sample_bounds(4_000, 16_000, window),
            Some((1_600, 4_000))
        );
        assert_eq!(speech_sample_bounds(100, 16_000, window), None);
    }

    /// Decodes a mono 16-bit PCM WAV into its sample rate and samples in [-1, 1]; enough for the repo's fixtures.
    fn decode_pcm16_mono(wav: &[u8]) -> (u32, Vec<f32>) {
        let u32_at = |at: usize| u32::from_le_bytes(wav[at..at + 4].try_into().unwrap());
        let mut rate = None;
        let mut at = 12;
        while at + 8 <= wav.len() {
            let size = u32_at(at + 4) as usize;
            let body = &wav[at + 8..(at + 8 + size).min(wav.len())];
            match &wav[at..at + 4] {
                b"fmt " => {
                    assert_eq!(&body[0..4], &[1, 0, 1, 0], "PCM, mono");
                    assert_eq!(&body[14..16], &[16, 0], "16-bit");
                    rate = Some(u32_at(at + 12));
                }
                b"data" => {
                    let samples = body
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|pair| f32::from(i16::from_le_bytes(*pair)) / 32_768.0)
                        .collect();
                    return (rate.expect("fmt precedes data"), samples);
                }
                _ => {}
            }
            // RIFF chunks are padded to an even size.
            at += 8 + size + size % 2;
        }
        panic!("no data chunk");
    }

    /// Pins the unit `merge_segments` assumes: if whisper.cpp reported seconds or milliseconds instead of
    /// centiseconds, the window below would be off by a factor of ten or more.
    #[test]
    #[ignore = "downloads and executes Bottie's pinned Silero VAD model"]
    fn live_silero_reports_segment_times_in_centiseconds() {
        let wav = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../docs/voice-mode-parts/samples/kokoro-fp32-short.wav"
        ))
        .expect("speech fixture");
        let (rate, speech) = decode_pcm16_mono(&wav);
        let speech = super::super::transcription::resample_linear(&speech, rate, 16_000);
        let speech_ms = (speech.len() * 1_000 / 16_000) as u64;
        // 1.5 s of silence, the spoken sample, then 1 s of silence.
        let lead_ms = 1_500;
        let mut samples = vec![0.0; 24_000];
        samples.extend_from_slice(&speech);
        samples.extend(std::iter::repeat_n(0.0, 16_000));

        let cache = std::env::temp_dir().join("bottie-live-speech-model");
        let mut vad = SileroVad::load(&cache).expect("pinned Silero model should load");
        let window = vad
            .speech_window(&samples)
            .expect("inference should complete")
            .expect("the sample contains speech");
        // The fixture may open with a little silence of its own, so allow up to 700 ms after the padding.
        assert!(
            (lead_ms - 200..=lead_ms + 700).contains(&window.start_ms),
            "{window:?}"
        );
        let speech_end = lead_ms + speech_ms;
        // The fixture trails off into silence before the file ends, so the end tolerance leans early.
        assert!(
            (speech_end - 1_000..=speech_end + 400).contains(&window.end_ms),
            "{window:?}, speech ends at {speech_end} ms"
        );
    }
}
