//! Speech-model failures with their native cause, and the rule for when one reaches the session diagnostics.

use std::{
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Mutex,
};

use crate::diagnostics::{Diagnostics, record_diagnostic};

use super::{lock, transcription::TranscriptionErrorCode};

/// One failed model load or inference. The microphone status carries only `code`; `cause` goes to the session
/// diagnostics, which Settings shows and can export, so it must stay free of paths and transcript text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct SpeechFailure {
    pub(super) code: TranscriptionErrorCode,
    /// Path-free reason, such as "host not found" or whisper.cpp's own error line.
    pub(super) cause: String,
}

impl SpeechFailure {
    pub(super) fn new(code: TranscriptionErrorCode, cause: impl Into<String>) -> Self {
        Self {
            code,
            cause: cause.into(),
        }
    }
}

/// Keeps the text before the first path separator, so no library message can carry a local path.
pub(super) fn path_free(text: &str) -> String {
    text.split(['/', '\\'])
        .next()
        .unwrap_or_default()
        .trim_end_matches(['\'', '"', ' '])
        .to_owned()
}

/// Names an I/O error without a path: its kind and OS code, or the text of an error a library made itself.
pub(super) fn io_cause(error: &io::Error) -> String {
    match error.raw_os_error() {
        // Some kinds only say "uncategorized error", so the number is what identifies the failure.
        Some(code) => format!("{} (os error {code})", error.kind()),
        None => path_free(&error.to_string()),
    }
}

/// Turns a panic into a failure, for workers that nothing restarts. The panic message becomes the cause, so `call`
/// must not handle transcript text.
pub(super) fn catch_panic<T>(call: impl FnOnce() -> T) -> Result<T, SpeechFailure> {
    catch_unwind(AssertUnwindSafe(call)).map_err(|payload| {
        let message = payload
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| payload.downcast_ref::<&str>().copied())
            .unwrap_or("no message");
        SpeechFailure::new(
            TranscriptionErrorCode::RecognitionFailed,
            format!("panicked: {}", path_free(message)),
        )
    })
}

/// What one [`FailureLog`] recorded for the latest failing capture.
#[derive(Default)]
struct Recorded {
    capture_id: u64,
    /// Failures recorded for this capture, or the one still lasting from an earlier capture.
    failures: Vec<SpeechFailure>,
    /// Whether a load or inference succeeded since the last failure.
    recovered: bool,
}

/// Records one model's failures in the session diagnostics without flooding their bounded history.
///
/// Inference runs up to eight times a second and a failed load repeats with every conversation turn, so a failure is
/// recorded once per capture. A later capture records it again only if a load or inference succeeded in between, if
/// another failure was recorded since, or if its entry has left the history.
pub(super) struct FailureLog {
    diagnostics: Diagnostics,
    level: &'static str,
    event: &'static str,
    recorded: Mutex<Recorded>,
}

impl FailureLog {
    /// `event` is the headline shown in Recent diagnostics.
    pub(super) fn new(diagnostics: Diagnostics, level: &'static str, event: &'static str) -> Self {
        Self {
            diagnostics,
            level,
            event,
            recorded: Mutex::default(),
        }
    }

    /// Takes one load or inference result. Must not run under the capture-state lock, which the audio callback needs.
    pub(super) fn report<T>(&self, capture_id: u64, outcome: &Result<T, SpeechFailure>) {
        let failure = match outcome {
            Ok(_) => {
                lock(&self.recorded).recovered = true;
                return;
            }
            Err(failure) => failure,
        };
        {
            let mut recorded = lock(&self.recorded);
            if recorded.capture_id != capture_id {
                let lasting = !recorded.recovered && self.is_listed();
                let last = recorded.failures.pop().filter(|_| lasting);
                recorded.failures = last.into_iter().collect();
                recorded.capture_id = capture_id;
            }
            recorded.recovered = false;
            if recorded.failures.contains(failure) {
                return;
            }
            recorded.failures.push(failure.clone());
        }
        tauri::async_runtime::block_on(record_diagnostic(
            &self.diagnostics,
            self.level,
            self.event,
            None,
            Some(&failure.cause),
        ));
    }

    /// Whether the bounded history still holds an entry from this log.
    fn is_listed(&self) -> bool {
        tauri::async_runtime::block_on(self.diagnostics.lock())
            .iter()
            .any(|entry| entry.event == self.event)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TranscriptionErrorCode::{ModelUnavailable, RecognitionFailed};

    #[test]
    fn a_failure_is_recorded_once_until_it_changes_or_comes_back() {
        let diagnostics = Diagnostics::default();
        let log = FailureLog::new(diagnostics.clone(), "warn", "Silence filter unavailable");
        let offline = || Err(SpeechFailure::new(ModelUnavailable, "host not found"));
        let full = || Err(SpeechFailure::new(ModelUnavailable, "no storage space"));
        let broken = || Err(SpeechFailure::new(RecognitionFailed, "failed to decode"));
        let steps = [
            (1, offline(), 1, "the first failure"),
            (1, offline(), 1, "the same one again"),
            (2, offline(), 1, "still failing in the next turn"),
            (3, full(), 2, "another cause with the same code"),
            (3, broken(), 3, "another cause within one capture"),
            (3, full(), 3, "two failures taking turns"),
            (3, Ok(()), 3, "working again"),
            (3, broken(), 3, "flickering within one capture"),
            (4, broken(), 3, "it did not work in between"),
            (4, Ok(()), 3, "working again"),
            (5, broken(), 4, "back in a later capture"),
        ];
        for (capture_id, outcome, expected, step) in steps {
            log.report(capture_id, &outcome);
            let entries = tauri::async_runtime::block_on(diagnostics.lock());
            assert_eq!(entries.len(), expected, "{step}");
        }
        let entries = tauri::async_runtime::block_on(diagnostics.lock());
        let entry = entries.front().unwrap();
        assert_eq!(
            (entry.level, entry.event.as_str(), entry.detail.as_deref()),
            ("warn", "Silence filter unavailable", Some("host not found"))
        );
    }

    #[test]
    fn a_lasting_failure_is_recorded_again_once_its_entry_left_the_history() {
        let diagnostics = Diagnostics::default();
        let log = FailureLog::new(diagnostics.clone(), "warn", "Silence filter unavailable");
        let offline = Err::<(), _>(SpeechFailure::new(ModelUnavailable, "host not found"));
        log.report(1, &offline);
        tauri::async_runtime::block_on(diagnostics.lock()).clear();
        log.report(2, &offline);
        assert_eq!(tauri::async_runtime::block_on(diagnostics.lock()).len(), 1);
    }

    #[test]
    fn a_panic_becomes_a_failure_with_its_message() {
        let failed = |cause: &str| Err::<(), _>(SpeechFailure::new(RecognitionFailed, cause));
        assert_eq!(catch_panic(|| 7), Ok(7));
        assert_eq!(
            catch_panic(|| panic!("broken model")),
            failed("panicked: broken model")
        );
        let path = "/Users/alice/vad.bin";
        assert_eq!(
            catch_panic(|| panic!("cannot read {path}")),
            failed("panicked: cannot read")
        );
    }

    #[test]
    fn io_errors_are_named_by_kind_and_code_or_by_their_own_text() {
        let denied = io::Error::from_raw_os_error(5);
        assert_eq!(io_cause(&denied), format!("{} (os error 5)", denied.kind()));
        assert_eq!(
            io_cause(&io::Error::other("bad certificate in /etc/ssl")),
            "bad certificate in"
        );
    }

    #[test]
    fn paths_are_cut_from_library_messages() {
        assert_eq!(
            path_free("failed to open '/Volumes/My Disk/vad.bin'"),
            "failed to open"
        );
        assert_eq!(
            path_free("failed to open 'C:\\Users\\a'"),
            "failed to open 'C:"
        );
        assert_eq!(path_free("host not found"), "host not found");
    }
}
