//! Stream sinks shared by the adapter tests.

use std::sync::atomic::{AtomicUsize, Ordering};

use super::{ProviderError, StreamSink, Usage};

/// Accepts every callback and counts the reports of a reply cut at the output limit (#351).
#[derive(Default)]
pub(super) struct LimitSink(AtomicUsize);

impl LimitSink {
    /// Returns the reports since the last call.
    pub(super) fn take_reports(&self) -> usize {
        self.0.swap(0, Ordering::Relaxed)
    }
}

impl StreamSink for LimitSink {
    fn text_delta(&self, _delta: String) -> Result<(), ProviderError> {
        Ok(())
    }

    fn reasoning_delta(&self, _delta: String) -> Result<(), ProviderError> {
        Ok(())
    }

    fn usage_updated(&self, _usage: Usage) -> Result<(), ProviderError> {
        Ok(())
    }

    fn output_limit_reached(&self) -> Result<(), ProviderError> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}
