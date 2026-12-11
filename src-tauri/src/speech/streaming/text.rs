//! Pure text shaping for streamed speech: reduce provider deltas to speakable text, then cut it into chunks.
//!
//! Nothing here owns a thread or touches an engine, so every rule is testable on plain strings.

use std::collections::VecDeque;

/// Total speakable text one session will accept before failing closed.
pub(super) const MAX_STREAM_TEXT_BYTES: usize = 32 * 1_024;
/// A first chunk prefers a complete short sentence, so the voice starts on natural prosody.
const FIRST_SENTENCE_MAX_WORDS: usize = 12;
/// Without a sentence end, a first chunk may still take a clause after this many words.
const FIRST_CLAUSE_MIN_WORDS: usize = 3;
/// Hard first-chunk bound when neither sentence nor clause boundary appears.
const FIRST_CHUNK_MAX_WORDS: usize = 8;
/// Later chunks follow sentence/clause boundaries but stay bounded for cancellation granularity.
const NEXT_CHUNK_MAX_WORDS: usize = 20;
/// A later clause split only happens after enough words for a natural pause.
const NEXT_CLAUSE_MIN_WORDS: usize = 6;
/// A held `[label](destination)` longer than this is spoken as plain text instead of waiting for more deltas.
const MAX_LINK_BYTES: usize = 2 * 1_024;

/// Converts provider deltas into speakable text, dropping code fences, link destinations, and inline markup.
#[derive(Default)]
pub(super) struct SpeakableReducer {
    buffer: String,
    accepted_bytes: usize,
    in_code_fence: bool,
    /// Set once the stream passed its byte cap; the session reads it to fail the reply.
    pub(super) failed: bool,
}

impl SpeakableReducer {
    /// Appends one provider delta and returns whatever text is now safe to speak.
    pub(super) fn push(&mut self, delta: &str) -> String {
        if self.failed {
            return String::new();
        }
        self.accepted_bytes = self.accepted_bytes.saturating_add(delta.len());
        if self.accepted_bytes > MAX_STREAM_TEXT_BYTES {
            self.failed = true;
            self.buffer.clear();
            return String::new();
        }
        self.buffer.push_str(delta);
        self.reduce(false)
    }

    /// Flushes all remaining speakable text at end of stream.
    pub(super) fn finish(&mut self) -> String {
        if self.failed {
            return String::new();
        }
        self.reduce(true)
    }

    fn reduce(&mut self, final_flush: bool) -> String {
        let mut output = String::new();
        loop {
            if self.in_code_fence {
                match self.buffer.find("```") {
                    Some(end) => {
                        self.buffer = self.buffer[end + 3..].to_owned();
                        self.in_code_fence = false;
                    }
                    None => {
                        if final_flush {
                            self.buffer.clear();
                        }
                        break;
                    }
                }
                continue;
            }

            let buffer = self.buffer.clone();
            let fence = buffer.find("```");
            let link = buffer.find('[');
            let boundary = safe_boundary(&buffer);

            let next_fence = match (fence, link) {
                (Some(fence_index), Some(link_index)) => Some(fence_index.min(link_index)),
                (Some(index), None) | (None, Some(index)) => Some(index),
                (None, None) => None,
            };

            match next_fence {
                Some(fence_index) if fence == Some(fence_index) => {
                    let before = &buffer[..fence_index];
                    output.push_str(&strip_markup(before));
                    self.buffer = buffer[fence_index + 3..].to_owned();
                    self.in_code_fence = true;
                }
                Some(link_index) => {
                    if link_index > 0 {
                        output.push_str(&strip_markup(&buffer[..link_index]));
                        self.buffer = buffer[link_index..].to_owned();
                        continue;
                    }
                    // The link starts at the buffer head: speak its label, never its destination.
                    match parse_link(&buffer, final_flush) {
                        Some((label, consumed)) => {
                            output.push_str(&label);
                            self.buffer = buffer[consumed..].to_owned();
                        }
                        None => break,
                    }
                }
                None => match boundary {
                    Some(index) => {
                        output.push_str(&strip_markup(&buffer[..=index]));
                        self.buffer = buffer[index + 1..].to_owned();
                    }
                    None if final_flush => {
                        output.push_str(&strip_markup(&buffer));
                        self.buffer.clear();
                        break;
                    }
                    None => break,
                },
            }
        }
        normalize_spacing(&output)
    }
}

/// Parses a leading `[label](destination)` or bare `[label]` into speakable label text and the bytes it consumed.
///
/// A link never spans a line or a code fence, so a bracket that cannot close before one is plain text and only the
/// `[` itself is consumed. Returns `None` only while the construct may still be completed by a later delta; at end of
/// stream every bracket resolves, so no text after it is ever lost.
fn parse_link(buffer: &str, final_flush: bool) -> Option<(String, usize)> {
    let scope_end = [buffer.find('\n'), buffer.find("```")]
        .into_iter()
        .flatten()
        .min();
    let scope = &buffer[..scope_end.unwrap_or(buffer.len())];
    // Holding stops once the construct can no longer grow: the line ended, the stream ended, or it is too long.
    let settled = final_flush || scope_end.is_some() || scope.len() > MAX_LINK_BYTES;
    let Some(close) = scope.find(']') else {
        return settled.then(|| (String::new(), 1));
    };
    let label = strip_markup(&scope[1..close]);
    let rest = &scope[close + 1..];
    if rest.starts_with('(') {
        return match rest.find(')') {
            Some(end) => Some((label, close + 1 + end + 1)),
            // The destination never closed: speak the label and drop the partial destination.
            None => settled.then_some((label, scope.len())),
        };
    }
    if rest.is_empty() && !settled {
        // A `(destination)` may still arrive in the next delta.
        return None;
    }
    // A bare `[label]`, such as a citation, is spoken as its label.
    Some((label, close + 1))
}

/// Chunks speakable text into bounded playback units.
#[derive(Default)]
pub(super) struct Chunker {
    partial: String,
    emitted_first_chunk: bool,
}

impl Chunker {
    /// Adds speakable text and drains whatever complete chunks it produced into `chunks`.
    pub(super) fn push(&mut self, text: &str, chunks: &mut VecDeque<String>) {
        self.partial.push_str(text);
        loop {
            let Some(chunk) = self.next_chunk() else {
                break;
            };
            chunks.push_back(chunk);
            self.emitted_first_chunk = true;
        }
    }

    /// Flushes the trailing partial chunk at end of stream.
    pub(super) fn finish(&mut self, chunks: &mut VecDeque<String>) {
        let remainder = self.partial.trim();
        if !remainder.is_empty() {
            chunks.push_back(remainder.to_owned());
        }
        self.partial.clear();
    }

    fn next_chunk(&mut self) -> Option<String> {
        let words = self.partial.split_whitespace().collect::<Vec<_>>();
        if words.is_empty() {
            return None;
        }
        let take = if self.emitted_first_chunk {
            sentence_end(&words, NEXT_CHUNK_MAX_WORDS)
                .or_else(|| clause_after(&words, NEXT_CLAUSE_MIN_WORDS, NEXT_CHUNK_MAX_WORDS))
                .or_else(|| (words.len() > NEXT_CHUNK_MAX_WORDS).then_some(NEXT_CHUNK_MAX_WORDS))
        } else {
            // Speak a complete short sentence when one fits; otherwise wait for a natural clause, and only cut at
            // the word cap when neither appears, so the first utterance does not end mid-phrase.
            sentence_end(&words, FIRST_SENTENCE_MAX_WORDS)
                .or_else(|| clause_after(&words, FIRST_CLAUSE_MIN_WORDS, FIRST_CHUNK_MAX_WORDS))
                .or_else(|| (words.len() > FIRST_CHUNK_MAX_WORDS).then_some(FIRST_CHUNK_MAX_WORDS))
        }?;
        let chunk = words[..take].join(" ");
        self.partial = words[take..].join(" ");
        Some(chunk)
    }
}

/// Index just after the first sentence-ending word within `limit`, if one appears.
fn sentence_end(words: &[&str], limit: usize) -> Option<usize> {
    words
        .iter()
        .take(limit)
        .enumerate()
        .find(|(_, word)| ends_sentence(word))
        .map(|(index, _)| index + 1)
}

/// Index just after the first clause boundary at or beyond `minimum`, within `limit`.
fn clause_after(words: &[&str], minimum: usize, limit: usize) -> Option<usize> {
    words
        .iter()
        .take(limit)
        .enumerate()
        .find(|(index, word)| index + 1 >= minimum && ends_clause(word))
        .map(|(index, _)| index + 1)
}

fn ends_sentence(word: &str) -> bool {
    word.chars()
        .last()
        .is_some_and(|character| matches!(character, '.' | '!' | '?'))
}

/// Returns the byte index of the last speakable boundary, if any.
fn safe_boundary(buffer: &str) -> Option<usize> {
    let mut boundary = None;
    for (index, character) in buffer.char_indices() {
        if matches!(character, '.' | '!' | '?' | ';' | ':' | '\n') {
            let following_space = buffer[index + character.len_utf8()..]
                .chars()
                .next()
                .is_some_and(char::is_whitespace);
            if following_space || index + character.len_utf8() == buffer.len() {
                boundary = Some(index);
            }
        }
    }
    boundary
}

fn ends_clause(word: &str) -> bool {
    word.chars()
        .last()
        .is_some_and(|character| matches!(character, '.' | '!' | '?' | ';' | ':' | ','))
}

fn strip_markup(text: &str) -> String {
    let characters = text.chars().collect::<Vec<_>>();
    let mut output = String::with_capacity(text.len());
    for (index, character) in characters.iter().enumerate() {
        let previous = index.checked_sub(1).and_then(|i| characters.get(i));
        let next = characters.get(index + 1);
        let inside_word = previous.is_some_and(|c| c.is_alphanumeric())
            && next.is_some_and(|c| c.is_alphanumeric());
        let preceded_by_word = previous.is_some_and(|c| c.is_alphanumeric());
        match character {
            // Emphasis and code markers never carry meaning in speech; keep them only inside a word (`snake_case`).
            '*' | '_' if !inside_word => {}
            // `#` is a heading marker unless it is part of a word such as `C#`.
            '#' if !preceded_by_word => {}
            '`' | '>' | '|' | '[' | ']' | '(' | ')' => {}
            '\n' | '\r' | '\t' => output.push(' '),
            other => output.push(*other),
        }
    }
    output
}

fn normalize_spacing(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut pending_space = false;
    for character in text.chars() {
        if character.is_whitespace() {
            pending_space = true;
            continue;
        }
        if pending_space {
            output.push(' ');
            pending_space = false;
        }
        output.push(character);
    }
    if pending_space {
        output.push(' ');
    }
    output
}
