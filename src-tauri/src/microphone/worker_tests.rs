//! Capture-owner replacement and release-gate reporting regression coverage.

use std::sync::{Arc, Mutex};

use super::{
    CaptureState, MicrophonePhase, TranscriptionErrorCode, failure::SpeechFailure, gate_reporter,
    lock, worker_can_be_replaced,
};
use crate::diagnostics::Diagnostics;

#[test]
fn permits_replacement_after_capture_stops_before_the_worker_reports_finished() {
    assert!(worker_can_be_replaced(MicrophonePhase::Idle, false));
    assert!(worker_can_be_replaced(MicrophonePhase::Captured, false));
    assert!(worker_can_be_replaced(MicrophonePhase::Error, false));
    assert!(!worker_can_be_replaced(MicrophonePhase::Starting, false));
    assert!(!worker_can_be_replaced(MicrophonePhase::Recording, false));
    assert!(worker_can_be_replaced(MicrophonePhase::Recording, true));
}

#[test]
fn a_release_gate_failure_reaches_the_status_and_the_diagnostics() {
    let shared = Arc::new(Mutex::new(CaptureState::default()));
    let diagnostics = Diagnostics::default();
    let report = gate_reporter(shared.clone(), diagnostics.clone());
    let code = TranscriptionErrorCode::ModelUnavailable;

    report(1, Err(SpeechFailure::new(code, "host not found")));
    assert_eq!(lock(&shared).gate_vad_error, Some(code));
    report(1, Ok(()));
    assert_eq!(lock(&shared).gate_vad_error, None);

    let entries = tauri::async_runtime::block_on(diagnostics.lock());
    let recorded: Vec<_> = entries
        .iter()
        .map(|entry| (entry.level, entry.event.as_str(), entry.detail.as_deref()))
        .collect();
    assert_eq!(
        recorded,
        [(
            "warn",
            "Silence filter failed: voice turns end on loudness alone",
            Some("host not found")
        )]
    );
}
