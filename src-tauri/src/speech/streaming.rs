//! Streaming speech: reduce a token stream to speakable chunks and play them in order.

use serde::Serialize;
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

mod text;

use text::{Chunker, MAX_STREAM_TEXT_BYTES, SpeakableReducer};

/// Poll cadence while waiting for one chunk to finish playing.
const IDLE_POLL_INTERVAL: Duration = Duration::from_millis(20);
/// A synchronous sink that never becomes idle is treated as failed rather than waited on forever.
const IDLE_WAIT_TIMEOUT: Duration = Duration::from_secs(10);
/// One bounded chunk (at most `text::NEXT_CHUNK_MAX_WORDS`) that is still playing after this long is treated as stuck.
const CHUNK_PLAYBACK_TIMEOUT: Duration = Duration::from_secs(60);

/// Path-free progress vocabulary for one streamed reply.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SessionProgress {
    /// No streamed speech has been requested.
    Idle,
    /// Text is accumulating but nothing is currently playing.
    Buffering,
    /// Playback has started; later chunks may still be waiting for text.
    Speaking,
    /// The reply was interrupted; queued chunks were dropped.
    Interrupted,
    /// The session failed and will not speak further text.
    Failed,
}

/// The narrow synchronous speech surface a streaming session needs.
pub(crate) trait SpeechSink: Send + Sync {
    /// Reports whether the underlying engine is not playing; `Err` means the engine failed.
    fn is_idle(&self) -> Result<bool, ()>;
    /// Starts one chunk. Must accept the chunk without waiting for playback to finish.
    fn speak(&self, text: &str) -> Result<(), ()>;
    /// Queues a follow-on chunk behind the current utterance without interrupting it.
    ///
    /// Returning `Err` means the engine cannot queue; the session then waits for idle and speaks the chunk normally.
    fn speak_after_current(&self, _text: &str) -> Result<(), ()> {
        Err(())
    }
    /// Interrupts current playback and drops anything the engine still holds.
    fn stop(&self) -> Result<(), ()>;
}

enum SessionCommand {
    Delta(String),
    End,
    Interrupt,
    Shutdown,
}

/// Owns one background worker that plays chunks strictly in order.
pub(crate) struct StreamingSpeechSession {
    commands: mpsc::Sender<SessionCommand>,
    progress: Arc<Mutex<SessionProgress>>,
    /// Checked by the worker on every iteration, so an interrupt never waits behind queued deltas.
    interrupted: Arc<AtomicBool>,
    /// Bounds the unbounded command queue: text past `MAX_STREAM_TEXT_BYTES` is refused at the sender.
    sent_bytes: AtomicUsize,
    thread: Option<JoinHandle<()>>,
}

impl StreamingSpeechSession {
    /// Starts a worker for one reply. The sink is shared with the controller that observes playback.
    pub(crate) fn start(sink: Arc<dyn SpeechSink>) -> Result<Self, ()> {
        let (commands, receiver) = mpsc::channel();
        let progress = Arc::new(Mutex::new(SessionProgress::Buffering));
        let interrupted = Arc::new(AtomicBool::new(false));
        let worker = Worker {
            receiver,
            sink,
            progress: progress.clone(),
            interrupted: interrupted.clone(),
        };
        let thread = thread::Builder::new()
            .name("bottie-streaming-speech".to_owned())
            .spawn(move || worker.run())
            .map_err(|_| ())?;
        Ok(Self {
            commands,
            progress,
            interrupted,
            sent_bytes: AtomicUsize::new(0),
            thread: Some(thread),
        })
    }

    /// Non-blocking push from the generation thread. Every word is kept; only text past the session cap is refused.
    /// The session then finishes speaking what it already queued and reports `Failed`, never a silent truncation.
    pub(crate) fn push_delta(&self, delta: &str) -> Result<(), ()> {
        let previous = self.sent_bytes.fetch_add(delta.len(), Ordering::SeqCst);
        if previous > MAX_STREAM_TEXT_BYTES {
            return Err(());
        }
        self.commands
            .send(SessionCommand::Delta(delta.to_owned()))
            .map_err(|_| ())
    }

    /// Marks the end of the reply; the worker flushes remaining text and drains playback on its own.
    pub(crate) fn end(&self) -> Result<(), ()> {
        self.commands.send(SessionCommand::End).map_err(|_| ())
    }

    /// Interrupts playback; queued chunks are dropped and the engine is stopped.
    pub(crate) fn interrupt(&self) -> Result<(), ()> {
        self.interrupted.store(true, Ordering::SeqCst);
        // Wakes a worker waiting for text; the flag alone already stops it within one poll interval.
        self.commands
            .send(SessionCommand::Interrupt)
            .map_err(|_| ())
    }

    /// Reads only bounded actor state, never waiting for playback.
    pub(crate) fn progress(&self) -> SessionProgress {
        *lock(&self.progress)
    }
}

impl Drop for StreamingSpeechSession {
    fn drop(&mut self) {
        if self.thread.is_none() {
            return;
        }
        // The flag stops the worker on its next iteration even if it never reads the queue again, so the join is
        // bounded by one in-flight engine call.
        self.interrupted.store(true, Ordering::SeqCst);
        let _ = self.commands.send(SessionCommand::Shutdown);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Worker {
    receiver: mpsc::Receiver<SessionCommand>,
    sink: Arc<dyn SpeechSink>,
    progress: Arc<Mutex<SessionProgress>>,
    interrupted: Arc<AtomicBool>,
}

impl Worker {
    fn run(self) {
        let Self {
            receiver,
            sink,
            progress,
            interrupted,
        } = self;
        let mut reducer = SpeakableReducer::default();
        let mut chunker = Chunker::default();
        let mut queue: VecDeque<String> = VecDeque::new();
        let mut session_progress = SessionProgress::Buffering;
        let mut speaking_since: Option<Instant> = None;
        // `None` until the first follow-up attempt; `Some(false)` means the engine cannot queue and idle-wait applies.
        let mut followups_supported: Option<bool> = None;
        let mut ending = false;
        // The reply passed the text cap: what is already queued still plays, then the session reports failure.
        let mut overflowed = false;
        let mut idle_deadline: Option<Instant> = None;
        let fail = |sink: &Arc<dyn SpeechSink>| {
            let _ = sink.stop();
            *lock(&progress) = SessionProgress::Failed;
        };

        loop {
            if interrupted.load(Ordering::SeqCst) {
                queue.clear();
                let _ = sink.stop();
                *lock(&progress) = SessionProgress::Interrupted;
                return;
            }
            // A chunk ready to play must not wait out the poll interval behind an empty command queue.
            let wait = if speaking_since.is_none() && !queue.is_empty() {
                Duration::ZERO
            } else {
                IDLE_POLL_INTERVAL
            };
            match receiver.recv_timeout(wait) {
                Ok(SessionCommand::Delta(delta)) => {
                    let speakable = reducer.push(&delta);
                    if reducer.failed && !overflowed {
                        overflowed = true;
                        ending = true;
                        chunker.finish(&mut queue);
                    }
                    if !speakable.is_empty() {
                        chunker.push(&speakable, &mut queue);
                    }
                }
                Ok(SessionCommand::End) => {
                    let speakable = reducer.finish();
                    if !speakable.is_empty() {
                        chunker.push(&speakable, &mut queue);
                    }
                    chunker.finish(&mut queue);
                    ending = true;
                }
                // The flag is the interrupt itself; the command only wakes this loop.
                Ok(SessionCommand::Interrupt) => continue,
                Ok(SessionCommand::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    let _ = sink.stop();
                    return;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }

            // Advance at most one playback step per iteration so commands stay responsive.
            if let Some(started) = speaking_since {
                match sink.is_idle() {
                    Ok(true) => {
                        speaking_since = None;
                        idle_deadline = None;
                    }
                    Ok(false) if started.elapsed() < CHUNK_PLAYBACK_TIMEOUT => {}
                    Ok(false) | Err(()) => return fail(&sink),
                }
            }

            // Queue later chunks behind the utterance that is still playing when the engine supports it: the queue plays
            // seamlessly instead of stopping, waiting for idle, and restarting between chunks.
            if speaking_since.is_some() && followups_supported != Some(false) && !queue.is_empty() {
                let chunk = queue
                    .front()
                    .expect("a non-empty queue has a front")
                    .clone();
                match sink.speak_after_current(&chunk) {
                    Ok(()) => {
                        queue.pop_front();
                        followups_supported = Some(true);
                        session_progress = SessionProgress::Speaking;
                    }
                    Err(()) => followups_supported = Some(false),
                }
            }

            if speaking_since.is_none() && !queue.is_empty() {
                // An engine error left over from an earlier utterance is not playback; `speak` clears it or fails.
                match sink.is_idle() {
                    Ok(true) | Err(()) => {
                        let chunk = queue.pop_front().expect("a non-empty queue has a front");
                        if sink.speak(&chunk).is_err() {
                            return fail(&sink);
                        }
                        speaking_since = Some(Instant::now());
                        session_progress = SessionProgress::Speaking;
                    }
                    Ok(false) => {
                        let deadline = idle_deadline.get_or_insert_with(Instant::now);
                        if deadline.elapsed() >= IDLE_WAIT_TIMEOUT {
                            return fail(&sink);
                        }
                    }
                }
            }

            if ending && speaking_since.is_none() && queue.is_empty() {
                *lock(&progress) = if overflowed {
                    SessionProgress::Failed
                } else {
                    SessionProgress::Idle
                };
                return;
            }
            *lock(&progress) = session_progress;
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests;
