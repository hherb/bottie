//! Catches the reason whisper.cpp logs for a failure.
//!
//! whisper-rs returns only a generic error when a call fails, and one Silero failure even comes back as
//! success. whisper.cpp does log the reason, on the thread that made the call. whisper-rs forwards those lines to the
//! `log` crate, so the logger here keeps the first error line per thread and [`native_call`] hands it to the caller.

use std::{cell::RefCell, sync::Once};

use log::{Level, LevelFilter, Log, Metadata, Record};
use whisper_rs::{WhisperError, install_logging_hooks};

use super::{
    failure::{SpeechFailure, path_free},
    transcription::TranscriptionErrorCode,
};

thread_local! {
    /// The first error line since the current [`native_call`] began: later lines usually report its consequences.
    static FIRST_ERROR: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// The process logger. It keeps whisper.cpp errors and ignores every other crate, which had no logger before either.
struct NativeErrorLog;

impl Log for NativeErrorLog {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() == Level::Error && metadata.target().starts_with("whisper_rs")
    }

    fn log(&self, record: &Record) {
        if self.enabled(record.metadata()) {
            FIRST_ERROR.with_borrow_mut(|first| {
                // whisper.cpp puts the model's path in some messages.
                first.get_or_insert_with(|| path_free(&record.args().to_string()));
            });
        }
    }

    fn flush(&self) {}
}

/// Runs one whisper.cpp call. A failure carries the first error line it logged, or whisper-rs's own text without one.
pub(super) fn native_call<T>(
    call: impl FnOnce() -> Result<T, WhisperError>,
) -> Result<T, SpeechFailure> {
    let (result, logged) = with_logged_error(call);
    result.map_err(|error| recognition_failure(logged.unwrap_or_else(|| error.to_string())))
}

/// Like [`native_call`], but an error line fails the call even when it returned success. Only for calls that report a
/// failure as success; elsewhere whisper.cpp may log an error and then recover.
pub(super) fn strict_native_call<T>(
    call: impl FnOnce() -> Result<T, WhisperError>,
) -> Result<T, SpeechFailure> {
    let (result, logged) = with_logged_error(call);
    match logged {
        Some(cause) => Err(recognition_failure(cause)),
        None => result.map_err(|error| recognition_failure(error.to_string())),
    }
}

/// Runs `call` and returns the first whisper.cpp error line it logged on this thread.
fn with_logged_error<T>(call: impl FnOnce() -> T) -> (T, Option<String>) {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        // With another logger installed first, a failed Silero compute would count as silence again and drop speech.
        let installed = log::set_logger(&NativeErrorLog).is_ok();
        debug_assert!(installed, "whisper.cpp errors need Bottie's own logger");
        if installed {
            log::set_max_level(LevelFilter::Error);
        }
        install_logging_hooks();
    });
    FIRST_ERROR.set(None);
    let result = call();
    (result, FIRST_ERROR.take())
}

fn recognition_failure(cause: String) -> SpeechFailure {
    SpeechFailure::new(TranscriptionErrorCode::RecognitionFailed, cause)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Logs the way whisper-rs does for a whisper.cpp error line.
    fn whisper_error(text: &str) {
        log::error!(target: "whisper_rs::whisper_logging_hook", "{text}");
    }

    #[test]
    fn a_failed_call_names_the_first_error_it_logged() {
        let failed = native_call(|| {
            whisper_error("whisper_vad_init: failed to open VAD model '/Users/alice/vad.bin'");
            whisper_error("a consequence");
            Err::<(), _>(WhisperError::NullPointer)
        });
        // The path is cut, not the reason before it.
        assert_eq!(
            failed,
            Err(recognition_failure(
                "whisper_vad_init: failed to open VAD model".into()
            ))
        );
        // The next call starts clean and falls back to whisper-rs's own text.
        assert_eq!(
            native_call(|| Err::<(), _>(WhisperError::NullPointer)),
            Err(recognition_failure(WhisperError::NullPointer.to_string()))
        );
    }

    #[test]
    fn only_a_strict_call_treats_a_logged_error_as_failure() {
        let logs_and_succeeds = || {
            whisper_error("whisper_vad_detect_speech: failed to compute VAD graph");
            Ok(7)
        };
        assert_eq!(native_call(logs_and_succeeds), Ok(7));
        assert_eq!(
            strict_native_call(logs_and_succeeds),
            Err(recognition_failure(
                "whisper_vad_detect_speech: failed to compute VAD graph".into()
            ))
        );
        // A line logged between calls, for example while a context is freed, must not fail the next call.
        whisper_error("from outside a call");
        assert_eq!(strict_native_call(|| Ok(7)), Ok(7));
        assert_eq!(
            strict_native_call(|| Err::<(), _>(WhisperError::NullPointer)),
            Err(recognition_failure(WhisperError::NullPointer.to_string()))
        );
    }

    #[test]
    fn other_crates_and_lower_levels_are_ignored() {
        let result = strict_native_call(|| {
            log::error!(target: "ureq", "unrelated");
            log::warn!(target: "whisper_rs::whisper_logging_hook", "only a warning");
            Ok(())
        });
        assert_eq!(result, Ok(()));
    }

    /// Proves the whole chain on the real library: whisper.cpp logs, whisper-rs forwards, and the cause arrives.
    #[test]
    fn a_real_whisper_failure_carries_its_logged_reason() {
        let failed = native_call(|| {
            whisper_rs::WhisperVadContext::new(
                "/nonexistent/bottie-vad.bin",
                whisper_rs::WhisperVadContextParams::default(),
            )
            .map(|_| ())
        });
        let cause = failed.unwrap_err().cause;
        assert!(cause.contains("failed to open VAD model"), "{cause}");
        assert!(!cause.contains("nonexistent"), "{cause}");
    }
}
