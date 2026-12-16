//! Speech-model failures with their native cause, and the rule for when one reaches the session diagnostics.

use std::sync::Mutex;

use crate::diagnostics::{Diagnostics, record_diagnostic};

use super::{lock, transcription::TranscriptionErrorCode};

/// One failed model load or inference. The WebView only gets `code`; `cause` is for the session diagnostics.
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

/// The last failure one [`FailureLog`] recorded.
struct Recorded {
    capture_id: u64,
    code: TranscriptionErrorCode,
    /// Whether the model worked again since.
    recovered: bool,
}

/// Records one model's failures in the session diagnostics without flooding their bounded history.
///
/// Inference runs up to eight times a second and a failed load repeats with every conversation turn, so a failure is
/// recorded once, and again only with another code or when it comes back in a later capture after working in between.
pub(super) struct FailureLog {
    diagnostics: Diagnostics,
    level: &'static str,
    event: &'static str,
    last: Mutex<Option<Recorded>>,
}

impl FailureLog {
    /// `event` is the headline shown in Recent diagnostics.
    pub(super) fn new(diagnostics: Diagnostics, level: &'static str, event: &'static str) -> Self {
        Self {
            diagnostics,
            level,
            event,
            last: Mutex::new(None),
        }
    }

    /// Takes one load or inference result. Must not run under the capture-state lock, which the audio callback needs.
    pub(super) fn report<T>(&self, capture_id: u64, outcome: &Result<T, SpeechFailure>) {
        let failure = match outcome {
            Ok(_) => {
                if let Some(last) = lock(&self.last).as_mut() {
                    last.recovered = true;
                }
                return;
            }
            Err(failure) => failure,
        };
        {
            let mut last = lock(&self.last);
            let known = last.as_ref().is_some_and(|last| {
                last.code == failure.code && (last.capture_id == capture_id || !last.recovered)
            });
            if known {
                return;
            }
            *last = Some(Recorded {
                capture_id,
                code: failure.code,
                recovered: false,
            });
        }
        tauri::async_runtime::block_on(record_diagnostic(
            &self.diagnostics,
            self.level,
            self.event,
            None,
            Some(&failure.cause),
        ));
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
        let steps = [
            (1, Err(ModelUnavailable), 1, "the first failure"),
            (1, Err(ModelUnavailable), 1, "the same one again"),
            (
                2,
                Err(ModelUnavailable),
                1,
                "still failing in the next turn",
            ),
            (2, Err(RecognitionFailed), 2, "another kind of failure"),
            (2, Ok(()), 2, "working again"),
            (
                2,
                Err(RecognitionFailed),
                2,
                "flickering within one capture",
            ),
            (2, Ok(()), 2, "working again"),
            (3, Err(RecognitionFailed), 3, "back in a later capture"),
        ];
        for (capture_id, outcome, expected, step) in steps {
            let outcome = outcome.map_err(|code| SpeechFailure::new(code, "host not found"));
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
