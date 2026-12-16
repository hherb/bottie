//! Tests for the streaming speech session and its text shaping; a child module so it reaches private items.

use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

#[derive(Default)]
struct FakeSink {
    spoken: Mutex<Vec<String>>,
    speaking: AtomicBool,
    stops: AtomicUsize,
    always_speaking: bool,
    fail_speak: bool,
    /// Simulates an engine whose `speak` blocks, such as a first call that loads the model.
    speak_delay: Duration,
    /// Simulates an engine that fails while the chunk it accepted is playing.
    fail_while_playing: bool,
    /// Simulates an engine that queues follow-on chunks behind the current utterance.
    supports_followups: bool,
    followup_calls: AtomicUsize,
    /// Remaining `is_idle` polls that report busy, so the worker reaches its follow-up branch.
    busy_polls: AtomicUsize,
}

impl FakeSink {
    fn always_speaking() -> Self {
        Self {
            always_speaking: true,
            ..Self::default()
        }
    }
}

impl SpeechSink for FakeSink {
    fn is_idle(&self) -> Result<bool, ()> {
        if self.busy_polls.load(Ordering::SeqCst) > 0 {
            self.busy_polls.fetch_sub(1, Ordering::SeqCst);
            return Ok(false);
        }
        // A follow-up-capable engine keeps the first utterance playing until the queued chunk arrives.
        if self.supports_followups && self.spoken.lock().unwrap().len() == 1 {
            return Ok(false);
        }
        if self.fail_while_playing && !self.spoken.lock().unwrap().is_empty() {
            return Err(());
        }
        if self.always_speaking {
            Ok(false)
        } else {
            Ok(!self.speaking.load(Ordering::SeqCst))
        }
    }

    fn speak_after_current(&self, text: &str) -> Result<(), ()> {
        if !self.supports_followups {
            return Err(());
        }
        self.followup_calls.fetch_add(1, Ordering::SeqCst);
        self.spoken.lock().unwrap().push(text.to_owned());
        Ok(())
    }

    fn speak(&self, text: &str) -> Result<(), ()> {
        if self.fail_speak {
            return Err(());
        }
        thread::sleep(self.speak_delay);
        self.spoken.lock().unwrap().push(text.to_owned());
        Ok(())
    }

    fn stop(&self) -> Result<(), ()> {
        self.stops.fetch_add(1, Ordering::SeqCst);
        self.speaking.store(false, Ordering::SeqCst);
        Ok(())
    }
}

fn wait_for(condition: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if condition() {
            return;
        }
        thread::sleep(Duration::from_millis(5));
    }
    panic!("condition not reached before deadline");
}

#[test]
fn reducer_speaks_link_labels_and_never_destinations() {
    let mut reducer = SpeakableReducer::default();
    let spoken = reducer.push("Read [the docs](https://example.com/secret) now.");
    assert!(spoken.contains("the docs"));
    assert!(!spoken.contains("example.com"));
    assert!(!spoken.contains("https"));
}

#[test]
fn reducer_speaks_text_before_an_unterminated_link_and_holds_the_link() {
    let mut reducer = SpeakableReducer::default();
    assert_eq!(reducer.push("Read [the docs](https://example.com"), "Read ");
    let spoken = reducer.push("/secret) now.");
    assert!(spoken.contains("docs"));
    assert!(!spoken.contains("example.com"));
}

#[test]
fn reducer_speaks_a_bare_bracket_and_everything_after_it() {
    let mut reducer = SpeakableReducer::default();
    let mut spoken = reducer.push("See note [1] for details. Then arr[0] is set.");
    spoken.push(' ');
    spoken.push_str(&reducer.finish());
    assert!(spoken.contains("See note 1 for details."), "{spoken}");
    assert!(spoken.contains("is set."), "{spoken}");
}

#[test]
fn reducer_holds_a_closed_label_until_it_knows_whether_a_destination_follows() {
    let mut reducer = SpeakableReducer::default();
    assert_eq!(reducer.push("Read [the docs]"), "Read ");
    let spoken = reducer.push("(https://example.com) now.");
    assert!(spoken.contains("the docs now."), "{spoken}");
    assert!(!spoken.contains("example.com"));
}

#[test]
fn reducer_flushes_an_unclosed_bracket_at_end_of_stream() {
    let mut reducer = SpeakableReducer::default();
    assert_eq!(reducer.push("The range [0, 10"), "The range ");
    assert_eq!(reducer.finish(), "0, 10");
}

#[test]
fn an_unmatched_bracket_never_reaches_across_a_code_fence() {
    let mut reducer = SpeakableReducer::default();
    let mut spoken = reducer
        .push("Ranges are half-open [0, n) in Python:\n```python\nx = a[0]\n```\nThat is all. ");
    spoken.push(' ');
    spoken.push_str(&reducer.finish());
    assert!(
        spoken.contains("Ranges are half-open 0, n in Python:"),
        "{spoken}"
    );
    assert!(spoken.contains("That is all."), "{spoken}");
    assert!(!spoken.contains("x = a"), "{spoken}");
}

#[test]
fn an_unmatched_bracket_releases_its_line_without_waiting_for_the_stream_to_end() {
    let mut reducer = SpeakableReducer::default();
    assert_eq!(reducer.push("See [the list"), "See ");
    let spoken = reducer.push(" below.\nNext line.");
    assert!(spoken.contains("the list below."), "{spoken}");
}

#[test]
fn words_split_across_reducer_emissions_keep_their_boundary() {
    let speak = |deltas: &[&str]| {
        let mut reducer = SpeakableReducer::default();
        let mut chunker = Chunker::default();
        let mut chunks = VecDeque::new();
        for delta in deltas {
            chunker.push(&reducer.push(delta), &mut chunks);
        }
        chunker.push(&reducer.finish(), &mut chunks);
        chunker.finish(&mut chunks);
        chunks.into_iter().collect::<Vec<_>>().join(" ")
    };
    assert_eq!(
        speak(&["Read [the docs]", "(https://example.com) now."]),
        "Read the docs now."
    );
    assert_eq!(speak(&["Heading\n", "Body text"]), "Heading Body text");
    assert_eq!(
        speak(&["The range [0, 10", " is open"]),
        "The range 0, 10 is open"
    );
}

#[test]
fn reducer_drops_code_fences_and_strips_markup() {
    let mut reducer = SpeakableReducer::default();
    let spoken = reducer.push("Here **is** `code`.\n```fn main() {}\n```");
    assert!(spoken.contains("Here is code."));
    assert!(!spoken.contains("fn main"));
    // The unclosed tail after the visible text must not leak code content.
    assert!(!reducer.finish().contains("fn main"));
}

#[test]
fn reducer_drops_a_code_fence_split_across_deltas() {
    // Both the opening and the closing fence arrive in two pieces: two backticks then one, and one then two.
    for deltas in [
        ["Intro.\n``", "`rust\nlet secret = 1;\n``", "`\nDone."],
        ["Intro.\n`", "``rust\nlet secret = 1;\n`", "``\nDone."],
    ] {
        let mut reducer = SpeakableReducer::default();
        let mut spoken = String::new();
        for delta in deltas {
            spoken.push_str(&reducer.push(delta));
            spoken.push(' ');
        }
        spoken.push_str(&reducer.finish());
        assert!(spoken.contains("Intro."), "{spoken}");
        assert!(spoken.contains("Done."), "{spoken}");
        assert!(!spoken.contains("secret"), "{spoken}");
        assert!(!spoken.contains("rust"), "{spoken}");
    }
}

#[test]
fn reducer_keeps_word_internal_symbols_readable() {
    let mut reducer = SpeakableReducer::default();
    assert_eq!(
        reducer.push("Try snake_case with C# today."),
        "Try snake_case with C# today."
    );
}

#[test]
fn reducer_strips_emphasis_and_code_markers() {
    let mut reducer = SpeakableReducer::default();
    assert_eq!(
        reducer.push("This is **important** and `inline` code."),
        "This is important and inline code."
    );
}

#[test]
fn chunker_prefers_a_complete_short_first_sentence() {
    let mut chunker = Chunker::default();
    let mut chunks = VecDeque::new();
    chunker.push(
        "The answer is simple. It depends on the details of your setup.",
        &mut chunks,
    );
    assert_eq!(chunks.front().unwrap(), "The answer is simple.");
    chunker.finish(&mut chunks);
    assert_eq!(
        chunks.pop_back().unwrap(),
        "It depends on the details of your setup."
    );
}

#[test]
fn chunker_does_not_split_an_early_comma_into_a_one_word_utterance() {
    let mut chunker = Chunker::default();
    let mut chunks = VecDeque::new();
    chunker.push("Sure, here is the answer.", &mut chunks);
    chunker.finish(&mut chunks);
    assert_eq!(chunks.pop_front().unwrap(), "Sure, here is the answer.");
}

#[test]
fn chunker_bounds_a_long_unpunctuated_first_sentence() {
    let mut chunker = Chunker::default();
    let mut chunks = VecDeque::new();
    chunker.push(
        "Sure, here is the quick answer and then a much longer second sentence follows.",
        &mut chunks,
    );
    assert_eq!(
        chunks.front().unwrap(),
        "Sure, here is the quick answer and then"
    );
    chunker.finish(&mut chunks);
    assert_eq!(
        chunks.pop_back().unwrap(),
        "a much longer second sentence follows."
    );
}

#[test]
fn chunker_preserves_every_word_in_order() {
    let input = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron";
    let mut chunker = Chunker::default();
    let mut chunks = VecDeque::new();
    chunker.push(input, &mut chunks);
    chunker.finish(&mut chunks);
    let joined = chunks.iter().cloned().collect::<Vec<_>>().join(" ");
    assert_eq!(joined, input);
}

#[test]
fn session_plays_chunks_in_order_then_drains() {
    let sink = Arc::new(FakeSink::default());
    let session = StreamingSpeechSession::start(sink.clone()).unwrap();
    session
        .push_delta("Sure, here is the quick answer. ")
        .unwrap();
    session
        .push_delta("The second sentence is a little longer. ")
        .unwrap();
    session.end().unwrap();
    wait_for(|| session.progress() == SessionProgress::Idle);
    let spoken = sink.spoken.lock().unwrap().clone();
    assert_eq!(
        spoken.first().map(String::as_str),
        Some("Sure, here is the quick answer.")
    );
    assert!(spoken.len() >= 2);
}

#[test]
fn interrupt_stops_the_sink_and_drops_queued_chunks() {
    let sink = Arc::new(FakeSink::always_speaking());
    let session = StreamingSpeechSession::start(sink.clone()).unwrap();
    session
        .push_delta("This will be queued but never spoken. ")
        .unwrap();
    session.interrupt().unwrap();
    wait_for(|| session.progress() == SessionProgress::Interrupted);
    assert!(sink.stops.load(Ordering::SeqCst) >= 1);
    assert!(sink.spoken.lock().unwrap().is_empty());
}

#[test]
fn a_burst_of_deltas_behind_a_slow_engine_speaks_every_word() {
    let sink = Arc::new(FakeSink {
        speak_delay: Duration::from_millis(30),
        ..FakeSink::default()
    });
    let session = StreamingSpeechSession::start(sink.clone()).unwrap();
    let words = (0..60).map(|index| format!("w{index}")).collect::<Vec<_>>();
    for word in &words {
        session.push_delta(&format!("{word} ")).unwrap();
    }
    session.end().unwrap();
    wait_for(|| session.progress() == SessionProgress::Idle);
    assert_eq!(sink.spoken.lock().unwrap().join(" "), words.join(" "));
}

#[test]
fn interrupt_and_drop_are_prompt_behind_a_long_queue() {
    let sink = Arc::new(FakeSink::always_speaking());
    let session = StreamingSpeechSession::start(sink.clone()).unwrap();
    for _ in 0..200 {
        session
            .push_delta("queued words that are never spoken. ")
            .unwrap();
    }
    let started = Instant::now();
    session.interrupt().unwrap();
    wait_for(|| session.progress() == SessionProgress::Interrupted);
    drop(session);
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(sink.spoken.lock().unwrap().is_empty());
}

#[test]
fn dropping_a_session_that_is_still_speaking_joins_promptly() {
    let sink = Arc::new(FakeSink::always_speaking());
    let session = StreamingSpeechSession::start(sink.clone()).unwrap();
    session.push_delta("One two three four. ").unwrap();
    let started = Instant::now();
    drop(session);
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(sink.stops.load(Ordering::SeqCst) >= 1);
}

#[test]
fn an_engine_failure_while_a_chunk_plays_fails_the_session() {
    let sink = Arc::new(FakeSink {
        fail_while_playing: true,
        ..FakeSink::default()
    });
    let session = StreamingSpeechSession::start(sink).unwrap();
    session.push_delta("One two three four. ").unwrap();
    wait_for(|| session.progress() == SessionProgress::Failed);
}

#[test]
fn a_reply_over_the_text_cap_finishes_what_it_queued_then_fails() {
    let sink = Arc::new(FakeSink::default());
    let session = StreamingSpeechSession::start(sink.clone()).unwrap();
    // Unspoken code still counts toward the cap, so a large listing crosses it right after the first sentence.
    session
        .push_delta("Here is the whole listing you asked for. ```\n")
        .unwrap();
    let code = "let value = 1;\n".repeat(256);
    let mut refused = false;
    for _ in 0..(MAX_STREAM_TEXT_BYTES / code.len() + 2) {
        refused |= session.push_delta(&code).is_err();
    }
    assert!(refused);
    wait_for(|| session.progress() == SessionProgress::Failed);
    // The sentence queued before the cap was still spoken in full, and playback was not cut off.
    assert_eq!(
        sink.spoken.lock().unwrap().join(" "),
        "Here is the whole listing you asked for."
    );
    assert_eq!(sink.stops.load(Ordering::SeqCst), 0);
}

#[test]
fn queued_followups_play_behind_the_playing_chunk_without_an_idle_wait() {
    let sink = Arc::new(FakeSink {
        supports_followups: true,
        ..FakeSink::default()
    });
    // Keep the sink reported busy long enough for the worker to reach its follow-up branch.
    sink.busy_polls.store(3, Ordering::SeqCst);
    let session = StreamingSpeechSession::start(sink.clone()).unwrap();
    session
        .push_delta("First part is here. Second part follows now. ")
        .unwrap();
    session.end().unwrap();
    wait_for(|| session.progress() == SessionProgress::Idle);
    assert_eq!(sink.followup_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        sink.spoken.lock().unwrap().as_slice(),
        ["First part is here.", "Second part follows now."]
    );
}

#[test]
fn failing_speak_marks_the_session_failed() {
    let sink = Arc::new(FakeSink {
        fail_speak: true,
        ..FakeSink::default()
    });
    let session = StreamingSpeechSession::start(sink).unwrap();
    session.push_delta("One two three four. ").unwrap();
    wait_for(|| session.progress() == SessionProgress::Failed);
}
