//! Off-thread Silero release gate for conversation capture.
//!
//! The energy VAD reacts within a frame or two but releases too eagerly in rooms with noise; Silero is accurate but far
//! too slow for the audio callback. A dedicated worker evaluates a trailing window roughly every 120 ms and publishes
//! the end of the last detected speech. While that end is recent, the capture path keeps classifying frames as speech so
//! the endpointer's hangover starts from the real end of the utterance.

use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard,
        mpsc::{Receiver, SyncSender, TrySendError, sync_channel},
    },
    thread::{self, JoinHandle},
};

use super::{
    failure::SpeechFailure,
    transcription::TranscriptionErrorCode,
    vad_silero::{LoadPerCapture, SileroVad, SpeechWindow},
};

/// A verdict older than this says nothing about the current frame.
const GATE_STALENESS_MS: u64 = 600;
/// How long a completed Silero segment keeps the frame classified as speech after its end.
const RELEASE_HOLD_MS: u64 = 300;
const COMMAND_CAPACITY: usize = 2;

/// Capture-relative result of the last Silero evaluation.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct VadVerdict {
    /// Capture this verdict belongs to; a new capture starts with the previous id and is ignored.
    pub(super) capture_id: u64,
    /// Capture-relative end of the evaluated window.
    pub(super) evaluated_at_ms: u64,
    /// Capture-relative end of the last speech segment Silero found, if any.
    pub(super) last_speech_end_ms: Option<u64>,
}

/// One trailing window for the VAD worker; samples are already 16 kHz mono.
pub(super) struct GateWindow {
    pub(super) capture_id: u64,
    pub(super) samples_16k: Vec<f32>,
    pub(super) window_end_ms: u64,
}

enum GateCommand {
    Window(GateWindow),
    Shutdown,
}

/// Cloneable sender used by the capture loop; windows are dropped rather than queued without bound.
#[derive(Clone)]
pub(super) struct VadGateSender {
    commands: SyncSender<GateCommand>,
}

impl VadGateSender {
    /// Offers one window to the worker; the newest verdict is always the one that matters.
    pub(super) fn try_window(&self, window: GateWindow) {
        match self.commands.try_send(GateCommand::Window(window)) {
            Ok(()) | Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {}
        }
    }
}

/// Owns the VAD worker and its latest verdict for one microphone controller.
pub(super) struct VadGate {
    commands: SyncSender<GateCommand>,
    verdict: Arc<Mutex<VadVerdict>>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl VadGate {
    /// Starts the worker immediately; the model loads and downloads inside it so capture is never blocked.
    /// `report` receives the capture id and the result of each load attempt (at most one per capture) and of each
    /// inference, so a failure reaches the status and the diagnostics, and the next success clears it.
    pub(super) fn start(
        cache_dir: PathBuf,
        report: impl Fn(u64, Result<(), SpeechFailure>) + Send + 'static,
    ) -> Self {
        let (commands, receiver) = sync_channel(COMMAND_CAPACITY);
        let verdict = Arc::new(Mutex::new(VadVerdict::default()));
        let shared = verdict.clone();
        let thread = thread::Builder::new()
            .name("bottie-silero-gate".to_owned())
            .spawn(move || {
                run_worker(
                    receiver,
                    shared,
                    || SileroVad::load(&cache_dir),
                    SileroVad::speech_window,
                    report,
                )
            })
            .expect("the Silero release-gate worker should start");
        Self {
            commands,
            verdict,
            thread: Mutex::new(Some(thread)),
        }
    }

    /// Returns the current verdict for the capture path to consult.
    pub(super) fn verdict(&self) -> Arc<Mutex<VadVerdict>> {
        self.verdict.clone()
    }

    /// Returns a cloneable sender for the capture loop.
    pub(super) fn sender(&self) -> VadGateSender {
        VadGateSender {
            commands: self.commands.clone(),
        }
    }
}

impl Drop for VadGate {
    fn drop(&mut self) {
        let _ = self.commands.try_send(GateCommand::Shutdown);
        if let Some(thread) = lock(&self.thread).take() {
            let _ = thread.join();
        }
    }
}

/// Whether a recent verdict still hears speech near the current frame.
pub(super) fn releases_speech(verdict: &VadVerdict, capture_id: u64, frame_ms: u64) -> bool {
    if verdict.capture_id != capture_id {
        return false;
    }
    if verdict.evaluated_at_ms.saturating_add(GATE_STALENESS_MS) < frame_ms {
        return false;
    }
    match verdict.last_speech_end_ms {
        Some(end) if end <= frame_ms && frame_ms.saturating_sub(end) < RELEASE_HOLD_MS => true,
        _ => false,
    }
}

/// Evaluates windows until shutdown. `load` and `infer` are Silero's; tests pass their own.
fn run_worker<V>(
    receiver: Receiver<GateCommand>,
    verdict: Arc<Mutex<VadVerdict>>,
    load: impl Fn() -> Result<V, SpeechFailure>,
    infer: impl Fn(&mut V, &[f32]) -> Result<Option<SpeechWindow>, SpeechFailure>,
    report: impl Fn(u64, Result<(), SpeechFailure>),
) {
    // Loading may download the pinned asset on first use; until it succeeds the gate simply reports nothing. A failed
    // load is retried on the next capture.
    let mut vad = LoadPerCapture::default();
    while let Ok(command) = receiver.recv() {
        match command {
            GateCommand::Shutdown => break,
            GateCommand::Window(window) => {
                let capture_id = window.capture_id;
                let evaluated = catch_unwind(AssertUnwindSafe(|| {
                    if let Some(load) = vad.ensure(capture_id, &load) {
                        report(capture_id, load);
                    }
                    if let Some(vad) = vad.value() {
                        let speech = infer(vad, &window.samples_16k);
                        publish_window(&window, speech, &verdict, &report);
                    }
                }));
                // Nothing restarts this worker, so a panic must not end it: that would disable the gate silently.
                if evaluated.is_err() {
                    vad.unload();
                    report(
                        capture_id,
                        Err(SpeechFailure::new(
                            TranscriptionErrorCode::RecognitionFailed,
                            "the release-gate worker panicked",
                        )),
                    );
                }
            }
        }
    }
}

/// Reports one inference result, then publishes its verdict.
///
/// The report runs while the verdict is unlocked: it takes the capture-state lock, and the capture path holds that lock
/// while it takes the verdict's.
fn publish_window(
    window: &GateWindow,
    speech: Result<Option<SpeechWindow>, SpeechFailure>,
    verdict: &Mutex<VadVerdict>,
    report: impl FnOnce(u64, Result<(), SpeechFailure>),
) {
    let next = window_verdict(window, &speech);
    report(window.capture_id, speech.map(|_| ()));
    if let Some(next) = next {
        *lock(verdict) = next;
    }
}

/// Turns one evaluated window into the verdict to publish, or `None` when inference failed: that is not silence, so
/// the last verdict stays and goes stale.
fn window_verdict(
    window: &GateWindow,
    speech: &Result<Option<SpeechWindow>, SpeechFailure>,
) -> Option<VadVerdict> {
    let window_start_ms = window
        .window_end_ms
        .saturating_sub(sample_window_ms(window.samples_16k.len()));
    Some(VadVerdict {
        capture_id: window.capture_id,
        evaluated_at_ms: window.window_end_ms,
        last_speech_end_ms: speech
            .as_ref()
            .ok()?
            .map(|SpeechWindow { end_ms, .. }| window_start_ms.saturating_add(end_ms)),
    })
}

fn sample_window_ms(samples_at_16k: usize) -> u64 {
    (samples_at_16k as u64).saturating_mul(1_000) / 16_000
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;

    fn inference_failure() -> SpeechFailure {
        SpeechFailure::new(
            TranscriptionErrorCode::RecognitionFailed,
            "failed to compute VAD graph",
        )
    }

    fn verdict(
        capture_id: u64,
        evaluated_at_ms: u64,
        last_speech_end_ms: Option<u64>,
    ) -> VadVerdict {
        VadVerdict {
            capture_id,
            evaluated_at_ms,
            last_speech_end_ms,
        }
    }

    #[test]
    fn a_recent_speech_end_keeps_the_frame_speaking_during_the_hold() {
        let recent = verdict(7, 1_000, Some(950));
        assert!(releases_speech(&recent, 7, 1_000));
        assert!(releases_speech(&recent, 7, 1_240));
        // The hold expires 300 ms after the segment end.
        assert!(!releases_speech(&recent, 7, 1_250));
    }

    #[test]
    fn a_stale_or_foreign_verdict_says_nothing() {
        let stale = verdict(7, 500, Some(480));
        assert!(!releases_speech(&stale, 7, 1_200));
        let foreign = verdict(8, 1_000, Some(950));
        assert!(!releases_speech(&foreign, 7, 1_000));
        let silent = verdict(7, 1_000, None);
        assert!(!releases_speech(&silent, 7, 1_000));
    }

    #[test]
    fn a_speech_end_in_the_future_is_ignored() {
        let verdict = verdict(7, 1_000, Some(1_100));
        assert!(!releases_speech(&verdict, 7, 1_000));
    }

    #[test]
    fn a_failed_inference_publishes_no_verdict_while_silence_does() {
        let window = GateWindow {
            capture_id: 7,
            samples_16k: vec![0.0; 24_000],
            window_end_ms: 2_000,
        };
        assert_eq!(window_verdict(&window, &Err(inference_failure())), None);
        assert_eq!(
            window_verdict(&window, &Ok(None)),
            Some(verdict(7, 2_000, None))
        );
        // Speech ending 1 s into a 1.5 s window that itself started 500 ms into the capture.
        let speech = SpeechWindow {
            start_ms: 200,
            end_ms: 1_000,
        };
        assert_eq!(
            window_verdict(&window, &Ok(Some(speech))),
            Some(verdict(7, 2_000, Some(1_500)))
        );
    }

    #[test]
    fn every_inference_is_reported_while_the_verdict_is_unlocked() {
        let window = GateWindow {
            capture_id: 7,
            samples_16k: vec![0.0; 24_000],
            window_end_ms: 2_000,
        };
        let before = verdict(7, 1_900, Some(1_800));
        for (speech, report, after) in [
            (Err(inference_failure()), Err(inference_failure()), before),
            (Ok(None), Ok(()), verdict(7, 2_000, None)),
        ] {
            let shared = Mutex::new(before);
            let mut reported = None;
            publish_window(&window, speech, &shared, |capture_id, outcome| {
                assert!(
                    shared.try_lock().is_ok(),
                    "reporting under the verdict lock can deadlock"
                );
                reported = Some((capture_id, outcome));
            });
            assert_eq!((reported, *lock(&shared)), (Some((7, report)), after));
        }
    }

    #[test]
    fn a_panicking_window_is_reported_and_the_worker_keeps_going() {
        let (commands, receiver) = sync_channel(3);
        for capture_id in [1, 1, 2] {
            commands
                .send(GateCommand::Window(GateWindow {
                    capture_id,
                    samples_16k: vec![0.0; 16_000],
                    window_end_ms: 1_000,
                }))
                .unwrap();
        }
        drop(commands);
        let shared = Arc::new(Mutex::new(VadVerdict::default()));
        let loads = Cell::new(0);
        let reports = RefCell::new(Vec::new());
        run_worker(
            receiver,
            shared.clone(),
            || {
                loads.set(loads.get() + 1);
                Ok(loads.get())
            },
            // The first loaded model is broken; the next one works.
            |model, _| {
                assert!(*model > 1, "broken model");
                Ok(None)
            },
            |capture_id, outcome| reports.borrow_mut().push((capture_id, outcome.is_ok())),
        );
        // Load, then the panic. The broken model is dropped and this capture has used its load attempt, so its second
        // window is skipped. The next capture loads a fresh model and is evaluated.
        assert_eq!(
            reports.into_inner(),
            [(1, true), (1, false), (2, true), (2, true)]
        );
        assert_eq!(loads.get(), 2);
        assert_eq!(*lock(&shared), verdict(2, 1_000, None));
    }

    #[test]
    fn window_duration_follows_sixteen_kilohertz() {
        assert_eq!(sample_window_ms(16_000), 1_000);
        assert_eq!(sample_window_ms(24_000), 1_500);
        assert_eq!(sample_window_ms(0), 0);
    }
}
