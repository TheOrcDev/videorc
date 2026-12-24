//! Point's words in the 3 s pieces (plan 274, W97).
//!
//! Point listens on the fast stream when the service offers it. When it
//! doesn't (the service has it off, the month's captions minutes are used
//! up, the connection failed), the speech goes up in 3 s pieces instead, and
//! those must mark too, only later. A piece is one finished transcript, so
//! two things differ from the stream: each word's time is worked out inside
//! the piece, and a phrase can be cut in two by the piece's end.
//!
//! Pure: the caption task owns the state and hands the commands to Point.

use super::{CAPTION_SAMPLE_RATE, CaptionSegment, SPEECH_WINDOW_SAMPLES, chunk_has_speech};
use crate::say_point::{PointCommand, parse};

/// How many words of a piece stay for the next one: longer than any phrase
/// Point knows by name or by pointing.
const TAIL_WORDS: usize = 8;
/// Pieces this close together are one stretch of speech.
const ADJACENT_SECONDS: f64 = 0.05;

/// One spoken word and when it was said on the capture timeline.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct SpokenWord {
    text: String,
    at_seconds: f64,
}

/// Where the speech sits in a piece, in seconds from its start: words are
/// spread over what was voiced, not over the silence around it. A piece with
/// no voiced window is taken whole.
pub(super) fn voiced_span(samples: &[i16]) -> (f64, f64) {
    let seconds = |count: usize| count as f64 / f64::from(CAPTION_SAMPLE_RATE);
    let mut voiced = samples
        .chunks(SPEECH_WINDOW_SAMPLES)
        .enumerate()
        .filter(|(_, window)| chunk_has_speech(window))
        .map(|(index, _)| index);
    let Some(first) = voiced.next() else {
        return (0.0, seconds(samples.len()));
    };
    let last = voiced.next_back().unwrap_or(first);
    (
        seconds(first * SPEECH_WINDOW_SAMPLES),
        seconds(((last + 1) * SPEECH_WINDOW_SAMPLES).min(samples.len())),
    )
}

/// The piece's words with their times. The service's segments are used when
/// they hold the same words as the text; otherwise a word's place in the
/// text gives its place in the voiced part.
pub(super) fn spoken_words(
    text: &str,
    segments: &[CaptionSegment],
    offset_seconds: f64,
    voiced: (f64, f64),
) -> Vec<SpokenWord> {
    let count = text.split_whitespace().count();
    let in_segments: usize = segments
        .iter()
        .map(|segment| segment.text.split_whitespace().count())
        .sum();
    if count > 0 && in_segments == count {
        return segments
            .iter()
            .flat_map(|segment| {
                spread(
                    &segment.text,
                    offset_seconds + segment.start_second.max(0.0),
                    offset_seconds + segment.end_second.max(segment.start_second).max(0.0),
                )
            })
            .collect();
    }
    spread(text, offset_seconds + voiced.0, offset_seconds + voiced.1)
}

fn spread(text: &str, start: f64, end: f64) -> Vec<SpokenWord> {
    let total = text
        .split_whitespace()
        .map(|word| word.chars().count() + 1)
        .sum::<usize>()
        .max(1) as f64;
    let mut before = 0usize;
    text.split_whitespace()
        .map(|word| {
            let at_seconds = start + (end - start).max(0.0) * (before as f64 / total);
            before += word.chars().count() + 1;
            SpokenWord {
                text: word.to_string(),
                at_seconds,
            }
        })
        .collect()
}

/// The end of the last piece, so "look at" and "this" in two pieces still
/// make one phrase.
#[derive(Debug, Default)]
pub(super) struct PieceTail {
    words: Vec<SpokenWord>,
    ends_at_seconds: f64,
    capture_epoch: u64,
}

impl PieceTail {
    /// The commands this piece completes, each with the second its pointing
    /// word was said. What the tail already gave alone never comes twice.
    pub(super) fn hear(
        &mut self,
        words: Vec<SpokenWord>,
        offset_seconds: f64,
        duration_seconds: f64,
        capture_epoch: u64,
    ) -> Vec<(PointCommand, f64)> {
        if self.capture_epoch != capture_epoch
            || (offset_seconds - self.ends_at_seconds).abs() > ADJACENT_SECONDS
        {
            self.words.clear();
        }
        let given: Vec<usize> = parse(&join(&self.words))
            .iter()
            .map(|phrase| phrase.anchor)
            .collect();
        let mut all = std::mem::take(&mut self.words);
        all.extend(words);
        let due = parse(&join(&all))
            .into_iter()
            .filter(|phrase| !given.contains(&phrase.anchor))
            .filter_map(|phrase| Some((phrase.command, word_at(&all, phrase.anchor)?)))
            .collect();
        let keep_from = all.len().saturating_sub(TAIL_WORDS);
        self.words = all.split_off(keep_from);
        self.ends_at_seconds = offset_seconds + duration_seconds;
        self.capture_epoch = capture_epoch;
        due
    }
}

fn join(words: &[SpokenWord]) -> String {
    words
        .iter()
        .map(|word| word.text.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

/// When the word holding byte `anchor` of the joined text was said.
fn word_at(words: &[SpokenWord], anchor: usize) -> Option<f64> {
    let mut end = 0;
    words.iter().find_map(|word| {
        end += word.text.len() + 1;
        (anchor < end).then_some(word.at_seconds)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::PointLook;

    fn hear(tail: &mut PieceTail, text: &str, offset: f64) -> Vec<(PointCommand, f64)> {
        tail.hear(spoken_words(text, &[], offset, (0.0, 3.0)), offset, 3.0, 1)
    }

    fn commands(due: Vec<(PointCommand, f64)>) -> Vec<PointCommand> {
        due.into_iter().map(|(command, _)| command).collect()
    }

    #[test]
    fn a_phrase_inside_one_piece_marks_at_its_pointing_word() {
        let mut tail = PieceTail::default();
        // "look at this" spoken from 1.0 to 2.2 s of a piece at 30 s.
        let words = spoken_words("look at this", &[], 30.0, (1.0, 2.2));
        let due = tail.hear(words, 30.0, 3.0, 1);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].0, PointCommand::Point(None));
        // "look at " is 8 of 13 characters.
        assert!((due[0].1 - (31.0 + 1.2 * 8.0 / 13.0)).abs() < 1e-9);
    }

    #[test]
    fn a_phrase_cut_by_the_pieces_end_still_marks_once() {
        for (first, second, wanted) in [
            (
                "okay so look at",
                "this right now",
                PointCommand::Point(None),
            ),
            ("and look", "at this", PointCommand::Point(None)),
            (
                "please circle",
                "this for them",
                PointCommand::Point(Some(PointLook::Circle)),
            ),
            ("fine never", "mind that", PointCommand::Clear),
        ] {
            let mut tail = PieceTail::default();
            assert!(hear(&mut tail, first, 0.0).is_empty(), "{first}");
            assert_eq!(commands(hear(&mut tail, second, 3.0)), [wanted], "{second}");
            assert!(
                hear(&mut tail, "and on we go", 6.0).is_empty(),
                "never twice"
            );
        }
    }

    #[test]
    fn a_phrase_the_last_piece_gave_never_comes_again() {
        let mut tail = PieceTail::default();
        assert_eq!(hear(&mut tail, "so look at this", 0.0).len(), 1);
        assert!(hear(&mut tail, "it is quite nice", 3.0).is_empty());
        // The same words again are a new mark.
        assert_eq!(hear(&mut tail, "now look at this", 6.0).len(), 1);
    }

    #[test]
    fn a_gap_or_a_new_recording_never_joins_two_halves() {
        let mut tail = PieceTail::default();
        assert!(hear(&mut tail, "look at", 0.0).is_empty());
        // A silent piece was skipped in between.
        assert!(hear(&mut tail, "this here thing", 6.0).is_empty());
        let mut tail = PieceTail::default();
        assert!(hear(&mut tail, "look at", 0.0).is_empty());
        let words = spoken_words("this too", &[], 3.0, (0.0, 3.0));
        assert!(tail.hear(words, 3.0, 3.0, 2).is_empty());
    }

    #[test]
    fn a_name_is_heard_in_a_piece() {
        let mut tail = PieceTail::default();
        let due = commands(hear(&mut tail, "highlight the Save button", 0.0));
        assert!(
            matches!(
                due.as_slice(),
                [PointCommand::Name {
                    look: Some(PointLook::Highlight),
                    ..
                }]
            ),
            "{due:?}"
        );
    }

    #[test]
    fn segments_time_the_words_when_they_hold_the_same_words() {
        let segment = |text: &str, start: f64, end: f64| CaptionSegment {
            text: text.to_string(),
            start_second: start,
            end_second: end,
        };
        let segments = [
            segment("look", 0.5, 0.7),
            segment("at", 0.7, 0.8),
            segment("this", 1.9, 2.1),
        ];
        let words = spoken_words("Look at this.", &segments, 10.0, (0.0, 3.0));
        assert!((words[2].at_seconds - 11.9).abs() < 1e-9);
        // Segments that hold other words are not trusted.
        let words = spoken_words("look at this now", &segments, 10.0, (0.0, 3.0));
        assert_eq!(words.len(), 4);
        assert!((words[0].at_seconds - 10.0).abs() < 1e-9);
    }

    #[test]
    fn words_are_spread_over_the_voiced_part_only() {
        let rate = CAPTION_SAMPLE_RATE as usize;
        let mut samples = vec![0i16; rate * 3];
        for (index, sample) in samples[rate..rate * 2].iter_mut().enumerate() {
            *sample = if index % 2 == 0 { 8_000 } else { -8_000 };
        }
        assert_eq!(voiced_span(&samples), (1.0, 2.0));
        assert_eq!(voiced_span(&vec![0i16; rate * 3]), (0.0, 3.0));
        assert_eq!(voiced_span(&[]), (0.0, 0.0));
    }
}
