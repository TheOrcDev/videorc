//! Plan 274 S4: finding a spoken name among the words on the screen. Pure.
//!
//! The OCR adapter (`say_point_ocr.rs`) reads the words with their boxes;
//! this module decides which one place, if any, the creator meant:
//!
//! - Words are compared after folding case and dropping punctuation, with an
//!   edit distance of 1 per 5 letters ("deploy" finds "Deploy" and "deplay").
//!   A spoken run of words matches a run of adjacent words in one line, or
//!   one word that OCR read without the space ("log in" and "Login").
//! - "Error" matches the lines that say `error`, `failed`, `panicked`,
//!   `exception` and the like (a small table), and grows to the line, as
//!   "line 40" and "the … line" do.
//! - A place word ("at the bottom", "top right") keeps only the matches in
//!   that third or quarter of the screen; the pointer breaks ties.
//! - **One clear winner or nothing:** the best match must score at least
//!   [`SCORE_FLOOR`] and [`CLEAR_WINNER`] times the runner-up. Two equal
//!   "Save" buttons and no pointer near either: no mark.
//!
//! Everything is in fractions of the frame, top-left origin: the screen
//! source's own space, the same as a `SourcePoint`.

/// A rectangle in fractions of the frame, top-left origin.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FracRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl FracRect {
    pub fn centre(&self) -> (f64, f64) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    pub fn right(&self) -> f64 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }

    pub fn union(&self, other: &FracRect) -> FracRect {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        FracRect {
            x,
            y,
            w: self.right().max(other.right()) - x,
            h: self.bottom().max(other.bottom()) - y,
        }
    }

    fn area(&self) -> f64 {
        self.w.max(0.0) * self.h.max(0.0)
    }

    fn overlap(&self, other: &FracRect) -> f64 {
        let w = self.right().min(other.right()) - self.x.max(other.x);
        let h = self.bottom().min(other.bottom()) - self.y.max(other.y);
        w.max(0.0) * h.max(0.0)
    }

    /// Whether two boxes are, for a reader, the same place.
    fn same_place(&self, other: &FracRect) -> bool {
        let smaller = self.area().min(other.area());
        smaller > 0.0 && self.overlap(other) / smaller > 0.5
    }

    /// How much of the shorter one's height the two share.
    fn vertical_share(&self, other: &FracRect) -> f64 {
        let shared = self.bottom().min(other.bottom()) - self.y.max(other.y);
        let shorter = self.h.min(other.h);
        if shorter <= 0.0 {
            0.0
        } else {
            (shared / shorter).max(0.0)
        }
    }
}

/// Overwrite a string's initialized heap bytes with zeroes before freeing them
/// so finalized screen-text buffers do not linger in freed allocator memory.
pub(crate) fn wipe_string(text: &mut String) {
    // SAFETY: `0..text.len()` are initialized bytes owned exclusively by
    // `text`; zeroes are valid UTF-8, and volatile writes plus a compiler
    // fence prevent dead-store elimination right before drop.
    let bytes = unsafe { text.as_bytes_mut() };
    for byte in bytes {
        // SAFETY: `byte` is a valid, aligned, exclusively borrowed `u8`.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    text.clear();
}

/// Overwrite a `Vec<char>`'s heap elements with NUL before freeing them.
fn wipe_chars(chars: &mut Vec<char>) {
    for ch in chars.iter_mut() {
        // SAFETY: `ch` is a valid, aligned, exclusively borrowed `char`.
        unsafe { std::ptr::write_volatile(ch, '\0') };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    chars.clear();
}

/// A heap string holding screen text that wipes its bytes on drop (even on
/// early return or unwind).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) struct WipedString(pub String);

impl std::ops::Deref for WipedString {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Drop for WipedString {
    fn drop(&mut self) {
        wipe_string(&mut self.0);
    }
}

/// One recognised word. Wipes its heap text on drop and never prints the text
/// in `Debug`.
#[derive(Clone, PartialEq)]
pub struct OcrWord {
    pub text: String,
    pub rect: FracRect,
}

impl Drop for OcrWord {
    fn drop(&mut self) {
        wipe_string(&mut self.text);
    }
}

impl std::fmt::Debug for OcrWord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OcrWord")
            .field("text_len", &self.text.len())
            .field("rect", &self.rect)
            .finish()
    }
}

/// One recognised line, its words in reading order. Never prints its words'
/// text in `Debug`.
#[derive(Clone, PartialEq)]
pub struct OcrLine {
    pub words: Vec<OcrWord>,
    pub rect: FracRect,
}

impl std::fmt::Debug for OcrLine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OcrLine")
            .field("words", &self.words.len())
            .field("rect", &self.rect)
            .finish()
    }
}

impl OcrLine {
    /// A line from its words; its box is theirs together (the fixtures;
    /// each reader builds its lines with the box it read).
    #[cfg(test)]
    pub fn from_words(words: Vec<OcrWord>) -> Option<Self> {
        let rect = words
            .iter()
            .map(|word| word.rect)
            .reduce(|a, b| a.union(&b))?;
        Some(Self { words, rect })
    }
}

/// What kind of thing was named: "the Save button", "the build error".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameKind {
    Button,
    Link,
    Line,
    Error,
    Tab,
    Field,
}

impl NameKind {
    pub fn from_word(word: &str) -> Option<Self> {
        Some(match word {
            "button" => Self::Button,
            "link" => Self::Link,
            "line" => Self::Line,
            "error" => Self::Error,
            "tab" => Self::Tab,
            "field" => Self::Field,
            _ => return None,
        })
    }

    /// The match grows to its whole line.
    fn takes_the_line(self) -> bool {
        matches!(self, Self::Line | Self::Error)
    }
}

/// Where on the screen: a third or a quarter of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Top,
    Bottom,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Middle,
}

impl Place {
    /// The part of the frame the place names, top-left origin.
    pub fn region(self) -> FracRect {
        const THIRD: f64 = 1.0 / 3.0;
        let (x, y, w, h) = match self {
            Self::Top => (0.0, 0.0, 1.0, THIRD),
            Self::Bottom => (0.0, 2.0 * THIRD, 1.0, THIRD),
            Self::Left => (0.0, 0.0, THIRD, 1.0),
            Self::Right => (2.0 * THIRD, 0.0, THIRD, 1.0),
            Self::TopLeft => (0.0, 0.0, 0.5, 0.5),
            Self::TopRight => (0.5, 0.0, 0.5, 0.5),
            Self::BottomLeft => (0.0, 0.5, 0.5, 0.5),
            Self::BottomRight => (0.5, 0.5, 0.5, 0.5),
            Self::Middle => (THIRD, THIRD, THIRD, THIRD),
        };
        FracRect { x, y, w, h }
    }

    fn holds(self, rect: &FracRect) -> bool {
        let (cx, cy) = rect.centre();
        let region = self.region();
        cx >= region.x && cx <= region.right() && cy >= region.y && cy <= region.bottom()
    }

    /// Whether any part of `rect` is in the place, its edges too: only then
    /// can the centre of something inside `rect` be.
    fn touches(self, rect: &FracRect) -> bool {
        /// Far less than a pixel, for the sums' rounding.
        const SLACK: f64 = 1e-6;
        let region = self.region();
        rect.x <= region.right() + SLACK
            && rect.right() >= region.x - SLACK
            && rect.y <= region.bottom() + SLACK
            && rect.bottom() >= region.y - SLACK
    }
}

/// A spoken name: "the Save button", "where it says deploy", "line 40",
/// "the error at the bottom".
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NameQuery {
    /// The spoken words to find, folded (no articles, no kind word).
    pub words: Vec<String>,
    pub kind: Option<NameKind>,
    pub line_number: Option<u32>,
    pub place: Option<Place>,
}

impl NameQuery {
    /// What the creator asked for, for the private "Didn't find" line.
    pub fn spoken(&self) -> String {
        if let Some(number) = self.line_number {
            return format!("line {number}");
        }
        match (self.words.is_empty(), self.kind) {
            (true, Some(NameKind::Error)) => "the error".to_string(),
            _ => self.words.join(" "),
        }
    }

    /// Whether saying where would leave lines out of
    /// [`Self::lines_that_matter`].
    pub fn a_place_would_help(&self) -> bool {
        self.place.is_none() && self.place_narrows()
    }

    /// An error named by its words can't be narrowed: whether any row on
    /// the whole screen reads as an error decides how they are looked for.
    fn place_narrows(&self) -> bool {
        self.kind != Some(NameKind::Error) || self.words.is_empty()
    }

    /// Which of the `lines` on the screen, by their boxes, can change what
    /// [`find`] says: with a place, those that reach into it. A reader that
    /// pays for each line leaves the rest out.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn lines_that_matter(&self, lines: &[FracRect]) -> Vec<usize> {
        let Some(place) = self.place.filter(|_| self.place_narrows()) else {
            return (0..lines.len()).collect();
        };
        // A row's match is the whole row, so it is read whole.
        let row = if self.kind == Some(NameKind::Error) || self.line_number.is_some() {
            rows(lines)
        } else {
            (0..lines.len()).collect()
        };
        let mut spans: Vec<Option<FracRect>> = vec![None; lines.len()];
        for (line, &row) in lines.iter().zip(&row) {
            spans[row] = Some(spans[row].map_or(*line, |span| span.union(line)));
        }
        (0..lines.len())
            .filter(|&index| spans[row[index]].is_some_and(|span| place.touches(&span)))
            .collect()
    }
}

/// The best match must score at least this (an exact word scores 1).
pub const SCORE_FLOOR: f64 = 0.75;
/// …and this many times the runner-up.
pub const CLEAR_WINNER: f64 = 1.5;
/// The pointer's tie-break reaches this far (a fraction of the frame): a
/// match under the pointer counts up to twice, one this far or more once.
const POINTER_REACH: f64 = 0.5;
/// The words "error" also finds.
const ERROR_WORDS: [&str; 9] = [
    "error",
    "errors",
    "err",
    "failed",
    "failure",
    "fail",
    "panicked",
    "exception",
    "fatal",
];

/// A folded word that says something went wrong. OCR keeps what follows
/// it in the same word ("error[E0308]:" folds to "errore0308"), so a long
/// enough error word may start one.
fn is_error_word(word: &str) -> bool {
    ERROR_WORDS
        .iter()
        .any(|error| word == *error || (error.len() >= 5 && word.starts_with(error)))
}

/// Fold a word for comparison: lower case, letters and digits only.
/// Pre-computes the exact UTF-8 byte length so the buffer never reallocates
/// and leaves unwiped intermediate copies on the heap.
pub fn fold(word: &str) -> String {
    let byte_len: usize = word
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .map(char::len_utf8)
        .sum();
    let mut out = String::with_capacity(byte_len);
    for ch in word
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
    {
        out.push(ch);
    }
    out
}

fn edit_distance(a: &str, b: &str) -> usize {
    let mut b_chars = Vec::with_capacity(b.chars().count());
    b_chars.extend(b.chars());
    let mut previous: Vec<usize> = (0..=b_chars.len()).collect();
    let mut current = vec![0; b_chars.len() + 1];
    for (i, ca) in a.chars().enumerate() {
        current[0] = i + 1;
        for (j, cb) in b_chars.iter().enumerate() {
            let substitute = previous[j] + usize::from(ca != *cb);
            current[j + 1] = substitute.min(previous[j + 1] + 1).min(current[j] + 1);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    let distance = previous[b_chars.len()];
    wipe_chars(&mut b_chars);
    distance
}

/// How well an on-screen word matches a spoken one (both folded): 1 when
/// equal, less per edit, `None` beyond 1 edit per 5 letters.
fn word_quality(spoken: &str, seen: &str) -> Option<f64> {
    if spoken.is_empty() || seen.is_empty() {
        return None;
    }
    if spoken == seen {
        return Some(1.0);
    }
    let allowed = spoken.chars().count() / 5;
    let distance = edit_distance(spoken, seen);
    (distance <= allowed).then_some(1.0 - 0.1 * distance as f64)
}

/// A word as read, folded, with its file-name stem ("notes.txt" is also
/// "notes") so a spoken name need not say the extension. Wipes its heap text
/// on drop.
struct Seen {
    word: String,
    stem: Option<String>,
    rect: FracRect,
}

impl Drop for Seen {
    fn drop(&mut self) {
        wipe_string(&mut self.word);
        if let Some(stem) = &mut self.stem {
            wipe_string(stem);
        }
    }
}

impl Seen {
    fn quality(&self, spoken: &str) -> Option<f64> {
        let word = word_quality(spoken, &self.word);
        let stem = self
            .stem
            .as_deref()
            .and_then(|stem| word_quality(spoken, stem));
        match (word, stem) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        }
    }
}

/// A spoken run of words at `start` in `line`: the quality and the box.
fn run_at(spoken: &[String], line: &[Seen], start: usize) -> Option<(f64, FracRect)> {
    let seen = line.get(start..start + spoken.len())?;
    let mut total = 0.0;
    let mut rect: Option<FracRect> = None;
    for (seen, spoken) in seen.iter().zip(spoken) {
        total += seen.quality(spoken)?;
        // The first word's own box, then the rest added: a one-word run is
        // its word's box exactly, as its line's is.
        rect = Some(rect.map_or(seen.rect, |rect| rect.union(&seen.rect)));
    }
    let rect = rect?;
    Some((total / spoken.len() as f64, rect))
}

/// A button or a tab inside running text ("Last deploy failed") counts
/// for this much of one standing on its own ("Deploy").
const IN_TEXT: f64 = 0.6;
/// Words this many characters' widths apart are not one run of text.
const APART_CHARS: f64 = 1.5;

/// Whether words `first..=last` of `line` stand apart from their
/// neighbours, as a button's label does, rather than sit in a sentence.
fn stands_apart(line: &[Seen], first: usize, last: usize) -> bool {
    let rect = line[first..=last]
        .iter()
        .skip(1)
        .fold(line[first].rect, |rect, seen| rect.union(&seen.rect));
    let letters: usize = line[first..=last]
        .iter()
        .map(|seen| seen.word.chars().count())
        .sum();
    let gap = APART_CHARS * rect.w / letters.max(1) as f64;
    let left = first == 0 || rect.x - line[first - 1].rect.right() >= gap;
    let right = line
        .get(last + 1)
        .is_none_or(|next| next.rect.x - rect.right() >= gap);
    left && right
}

struct Candidate {
    quality: f64,
    rect: FracRect,
}

fn folded_line(line: &OcrLine) -> Vec<Seen> {
    let mut out = Vec::new();
    for word in &line.words {
        let mut folded = fold(&word.text);
        if folded.is_empty() {
            wipe_string(&mut folded);
            continue;
        }
        let stem = word.text.split_once('.').and_then(|(stem, _)| {
            let mut stem = fold(stem);
            if stem.is_empty() || stem == folded {
                wipe_string(&mut stem);
                None
            } else {
                Some(stem)
            }
        });
        out.push(Seen {
            word: folded,
            stem,
            rect: word.rect,
        });
    }
    out
}

/// The visual row a gutter number starts: its own line plus the nearest
/// line to its right on the same row ("line 40" in an editor, where the
/// number and the code are read as two lines).
fn row_from(lines: &[OcrLine], index: usize) -> FracRect {
    let number = &lines[index];
    lines
        .iter()
        .enumerate()
        .filter(|(other, line)| {
            *other != index
                && line.rect.x >= number.rect.x
                && number.rect.vertical_share(&line.rect) > 0.5
        })
        .min_by(|(_, a), (_, b)| a.rect.x.total_cmp(&b.rect.x))
        .filter(|(_, line)| line.rect.x - number.rect.right() < 0.1)
        .map_or(number.rect, |(_, line)| number.rect.union(&line.rect))
}

/// Lines this far apart across (a fraction of the frame) are not one row.
const ROW_GAP: f64 = 0.1;

/// Whether `other` sits on `line`'s visual row, near it (`line` itself too).
fn on_row(line: &FracRect, other: &FracRect) -> bool {
    let gap = (other.x - line.right()).max(line.x - other.right());
    line.vertical_share(other) > 0.5 && gap < ROW_GAP
}

/// Each line's visual row, as the index of one line on it: lines joined
/// through near neighbours on the same row, transitively, so a row a reader
/// split into three or more spans is still one row (Neon review, #3282).
fn rows(lines: &[FracRect]) -> Vec<usize> {
    fn root(row: &mut [usize], mut index: usize) -> usize {
        while row[index] != index {
            row[index] = row[row[index]];
            index = row[index];
        }
        index
    }
    let mut row: Vec<usize> = (0..lines.len()).collect();
    for a in 0..lines.len() {
        for b in a + 1..lines.len() {
            let (first, second) = (&lines[a], &lines[b]);
            if on_row(first, second) || on_row(second, first) {
                let (ra, rb) = (root(&mut row, a), root(&mut row, b));
                if ra != rb {
                    row[rb] = ra;
                }
            }
        }
    }
    (0..lines.len())
        .map(|index| root(&mut row, index))
        .collect()
}

/// `need_error_word`: an error named by kind is looked for only on rows
/// that say error (see [`find`] for when that is relaxed).
fn candidates(query: &NameQuery, lines: &[OcrLine], need_error_word: bool) -> Vec<Candidate> {
    let mut found = Vec::new();
    if let Some(number) = query.line_number {
        let number = number.to_string();
        for (index, line) in lines.iter().enumerate() {
            if folded_line(line)
                .first()
                .is_some_and(|seen| seen.word == number)
            {
                found.push(Candidate {
                    quality: 1.0,
                    rect: row_from(lines, index),
                });
            }
        }
        return found;
    }
    let errors_only = query.kind == Some(NameKind::Error);
    let labelled = matches!(query.kind, Some(NameKind::Button | NameKind::Tab));
    let rows_found = if errors_only {
        rows(&lines.iter().map(|line| line.rect).collect::<Vec<_>>())
    } else {
        Vec::new()
    };
    let row_of = &rows_found;
    let on_its_row = |index: usize| {
        let row = row_of.get(index).copied();
        lines
            .iter()
            .enumerate()
            .filter(move |(other, _)| row.is_some_and(|row| row_of[*other] == row))
            .map(|(_, other)| other)
    };
    for (index, line) in lines.iter().enumerate() {
        let words = folded_line(line);
        // An error's row: a reader may split one row where its colours
        // change (rustc's red "error[E0308]:" and the white message after
        // it), so the error word may be on a line beside this one.
        let row = on_its_row(index)
            .map(|other| other.rect)
            .reduce(|a, b| a.union(&b))
            .unwrap_or(line.rect);
        let row_says_error = || {
            on_its_row(index).any(|other| {
                folded_line(other)
                    .iter()
                    .any(|seen| is_error_word(&seen.word))
            })
        };
        if errors_only && need_error_word && !row_says_error() {
            continue;
        }
        let placed = |quality: f64, first: usize, last: usize| {
            if labelled && !stands_apart(&words, first, last) {
                quality * IN_TEXT
            } else {
                quality
            }
        };
        let grow = |rect: FracRect| {
            if query.kind.is_some_and(NameKind::takes_the_line) {
                row
            } else {
                rect
            }
        };
        if query.words.is_empty() {
            if errors_only {
                found.push(Candidate {
                    quality: 1.0,
                    rect: row,
                });
            }
            continue;
        }
        for start in 0..words.len() {
            if let Some((quality, rect)) = run_at(&query.words, &words, start) {
                found.push(Candidate {
                    quality: placed(quality, start, start + query.words.len() - 1),
                    rect: grow(rect),
                });
            }
        }
        // "log in" read as "Login": the spoken words joined, as one word.
        if query.words.len() > 1 {
            let joined = query.words.concat();
            for (index, seen) in words.iter().enumerate() {
                if let Some(quality) = seen.quality(&joined) {
                    found.push(Candidate {
                        quality: placed(quality, index, index),
                        rect: grow(seen.rect),
                    });
                }
            }
        }
    }
    found
}

/// The one place `query` names among `lines`, or `None` when nothing
/// matches well enough or no match is clearly the best. `pointer`, in the
/// same fractions, breaks ties.
pub fn find(query: &NameQuery, lines: &[OcrLine], pointer: Option<(f64, f64)>) -> Option<FracRect> {
    // Each place once: its words' quality, and that quality weighed by the
    // pointer's nearness.
    let mut scored: Vec<(f64, f64, FracRect)> = Vec::new();
    let mut found = candidates(query, lines, true);
    // An error named by its words ("the mismatched types error") on a screen
    // where no row reads as an error: Windows' reader drops a token such as
    // rustc's "error[E0308]:" whole, so the words alone find it. A bare "the
    // error" still needs an error word.
    if found.is_empty() && query.kind == Some(NameKind::Error) && !query.words.is_empty() {
        found = candidates(query, lines, false);
    }
    for candidate in found {
        if query
            .place
            .is_some_and(|place| !place.holds(&candidate.rect))
        {
            continue;
        }
        let nearness = pointer.map_or(0.0, |(px, py)| {
            let (cx, cy) = candidate.rect.centre();
            1.0 - ((cx - px).hypot(cy - py) / POINTER_REACH).min(1.0)
        });
        let score = candidate.quality * (1.0 + nearness);
        // One place found two ways (a run and a joined word): keep its best.
        if let Some(same) = scored
            .iter_mut()
            .find(|(_, _, rect)| rect.same_place(&candidate.rect))
        {
            if score > same.1 {
                *same = (candidate.quality.max(same.0), score, candidate.rect);
            } else {
                same.0 = same.0.max(candidate.quality);
            }
            continue;
        }
        scored.push((candidate.quality, score, candidate.rect));
    }
    // A name clear on its words alone marks wherever the pointer is: the
    // pointer only breaks what the words leave open (Mac check, #3282: the
    // Deploy button lost to "Last deploy failed" nearer the pointer).
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    let (quality, _, rect) = *scored.first()?;
    if quality >= SCORE_FLOOR
        && scored
            .get(1)
            .is_none_or(|(runner_up, _, _)| quality >= CLEAR_WINNER * runner_up)
    {
        return Some(rect);
    }
    scored.sort_by(|a, b| b.1.total_cmp(&a.1));
    let (_, best, rect) = *scored.first()?;
    let clear = scored
        .get(1)
        .is_none_or(|(_, runner_up, _)| best >= CLEAR_WINNER * runner_up);
    (best >= SCORE_FLOOR && clear).then_some(rect)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> FracRect {
        FracRect { x, y, w, h }
    }

    /// A line of words laid out left to right from (x, y), each word as
    /// wide as its letters.
    fn line(x: f64, y: f64, text: &str) -> OcrLine {
        let mut at = x;
        let words = text
            .split_whitespace()
            .map(|word| {
                let w = word.chars().count() as f64 * 0.006;
                let placed = OcrWord {
                    text: word.to_string(),
                    rect: rect(at, y, w, 0.02),
                };
                at += w + 0.004;
                placed
            })
            .collect();
        OcrLine::from_words(words).unwrap()
    }

    /// A row of buttons: labels well apart, read as one line.
    fn buttons(x: f64, y: f64, labels: &[&str]) -> OcrLine {
        let mut at = x;
        let words = labels
            .iter()
            .map(|label| {
                let w = label.chars().count() as f64 * 0.006;
                let placed = OcrWord {
                    text: label.to_string(),
                    rect: rect(at, y, w, 0.02),
                };
                at += w + 0.03;
                placed
            })
            .collect();
        OcrLine::from_words(words).unwrap()
    }

    fn named(words: &[&str], kind: Option<NameKind>, place: Option<Place>) -> NameQuery {
        NameQuery {
            words: words.iter().map(|word| word.to_string()).collect(),
            kind,
            line_number: None,
            place,
        }
    }

    #[test]
    fn words_fold_and_forgive_one_edit_per_five_letters() {
        assert_eq!(fold("Deploy…"), "deploy");
        assert_eq!(fold("“Save”"), "save");
        assert_eq!(word_quality("deploy", "deploy"), Some(1.0));
        assert_eq!(word_quality("deploy", "deplay"), Some(0.9));
        assert_eq!(
            word_quality("save", "safe"),
            None,
            "four letters: exact only"
        );
        assert_eq!(word_quality("deploy", "dplay"), None);
        assert_eq!(edit_distance("kitten", "sitting"), 3);
    }

    #[test]
    fn a_name_finds_its_one_place() {
        let lines = [
            line(0.1, 0.1, "File Edit View"),
            buttons(0.7, 0.9, &["Cancel", "Save"]),
        ];
        let found = find(
            &named(&["save"], Some(NameKind::Button), None),
            &lines,
            None,
        )
        .unwrap();
        assert_eq!(found, lines[1].words[1].rect);
        // OCR's misread still finds it.
        let lines = [line(0.4, 0.5, "Deplay now")];
        assert!(find(&named(&["deploy"], None, None), &lines, None).is_some());
    }

    #[test]
    fn a_run_of_words_and_a_joined_word_both_match() {
        let lines = [line(0.2, 0.2, "Open recent project")];
        let found = find(&named(&["recent", "project"], None, None), &lines, None).unwrap();
        assert_eq!(found, lines[0].words[1].rect.union(&lines[0].words[2].rect));
        let lines = [line(0.2, 0.2, "Login")];
        assert!(find(&named(&["log", "in"], None, None), &lines, None).is_some());
    }

    #[test]
    fn two_equal_matches_mark_nothing_and_the_pointer_breaks_the_tie() {
        let lines = [line(0.1, 0.1, "Save"), line(0.8, 0.8, "Save")];
        let query = named(&["save"], Some(NameKind::Button), None);
        assert_eq!(find(&query, &lines, None), None);
        // Equally far from both: still no mark.
        assert_eq!(find(&query, &lines, Some((0.5, 0.5))), None);
        let near_second = find(&query, &lines, Some((0.82, 0.8))).unwrap();
        assert_eq!(near_second, lines[1].rect);
    }

    #[test]
    fn a_place_word_keeps_only_its_part_of_the_screen() {
        let lines = [line(0.1, 0.1, "Save"), line(0.8, 0.8, "Save")];
        let query = named(&["save"], None, Some(Place::Bottom));
        assert_eq!(find(&query, &lines, None), Some(lines[1].rect));
        let query = named(&["save"], None, Some(Place::TopLeft));
        assert_eq!(find(&query, &lines, None), Some(lines[0].rect));
        let query = named(&["save"], None, Some(Place::Middle));
        assert_eq!(find(&query, &lines, None), None);
    }

    /// The lines a place leaves out never change the answer, on screens
    /// full of the same few words, with rows split into spans.
    #[test]
    fn the_lines_a_place_leaves_out_never_change_the_answer() {
        const TEXTS: [&str; 8] = [
            "Save",
            "error[E0308]: mismatched types",
            "12",
            "12 let name = save",
            "Last deploy failed",
            "Deploy",
            "mismatched types",
            "open the file",
        ];
        const PLACES: [Place; 9] = [
            Place::Top,
            Place::Bottom,
            Place::Left,
            Place::Right,
            Place::TopLeft,
            Place::TopRight,
            Place::BottomLeft,
            Place::BottomRight,
            Place::Middle,
        ];
        let mut seed = 7_u64;
        let mut roll = |below: usize| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((seed >> 33) as usize) % below
        };
        let error = Some(NameKind::Error);
        let mut queries = vec![
            named(&["save"], None, None),
            named(&["save"], Some(NameKind::Line), None),
            named(&["deploy"], Some(NameKind::Button), None),
            named(&[], error, None),
            named(&["mismatched", "types"], error, None),
        ];
        queries.push(NameQuery {
            line_number: Some(12),
            ..NameQuery::default()
        });
        let (mut left_out, mut marked) = (0, [0; 6]);
        for _ in 0..3_000 {
            let lines: Vec<OcrLine> = (0..2 + roll(7))
                .map(|_| {
                    let (x, y) = (roll(17) as f64 * 0.05, roll(12) as f64 * 0.08);
                    line(x, y, TEXTS[roll(TEXTS.len())])
                })
                .collect();
            // The detector's boxes are a little wider than the words.
            let boxes: Vec<FracRect> = lines
                .iter()
                .map(|line| FracRect {
                    x: line.rect.x - 0.004,
                    w: line.rect.w + 0.008,
                    ..line.rect
                })
                .collect();
            for (index, query) in queries.iter().enumerate() {
                assert_eq!(query.lines_that_matter(&boxes).len(), lines.len());
                for place in PLACES {
                    let query = NameQuery {
                        place: Some(place),
                        ..query.clone()
                    };
                    let kept = query.lines_that_matter(&boxes);
                    left_out += lines.len() - kept.len();
                    let part: Vec<OcrLine> =
                        kept.iter().map(|&index| lines[index].clone()).collect();
                    let found = find(&query, &lines, None);
                    assert_eq!(find(&query, &part, None), found, "{query:?} in {lines:?}");
                    marked[index] += usize::from(found.is_some());
                }
            }
        }
        assert!(left_out > 100_000, "only {left_out} left out");
        assert!(marked.iter().all(|&found| found > 100), "{marked:?}");
    }

    #[test]
    fn saying_where_helps_unless_it_was_said_or_can_not() {
        let error = Some(NameKind::Error);
        assert!(named(&["save"], None, None).a_place_would_help());
        assert!(named(&[], error, None).a_place_would_help());
        assert!(!named(&["save"], None, Some(Place::Top)).a_place_would_help());
        assert!(!named(&["types"], error, None).a_place_would_help());
    }

    #[test]
    fn nothing_under_the_floor_is_marked() {
        let lines = [line(0.1, 0.1, "Saved settings")];
        assert_eq!(
            find(&named(&["frobnicate"], None, None), &lines, None),
            None
        );
        assert_eq!(find(&named(&["save"], None, None), &lines, None), None);
    }

    #[test]
    fn the_error_is_the_line_that_says_so() {
        let lines = [
            line(0.02, 0.10, "Compiling videorc v0.1.0"),
            line(0.02, 0.85, "error[E0308]: mismatched types"),
            line(0.02, 0.90, "warning: unused variable"),
        ];
        let query = named(&[], Some(NameKind::Error), Some(Place::Bottom));
        assert_eq!(find(&query, &lines, None), Some(lines[1].rect));
        // "failed" and "panicked" count too.
        let lines = [line(0.02, 0.5, "thread main panicked at src/lib.rs")];
        assert_eq!(
            find(&named(&[], Some(NameKind::Error), None), &lines, None),
            Some(lines[0].rect)
        );
        // A reader that splits the row where rustc's colour changes: the
        // message beside the error word is still that error, and the mark
        // is the whole row.
        let lines = [
            line(0.02, 0.10, "error[E0308]:"),
            line(0.10, 0.10, "mismatched types"),
            line(0.02, 0.40, "mismatched types are fine here"),
        ];
        let query = named(&["mismatched", "types"], Some(NameKind::Error), None);
        assert_eq!(
            find(&query, &lines, None),
            Some(lines[0].rect.union(&lines[1].rect))
        );
        let bare = named(&[], Some(NameKind::Error), None);
        assert_eq!(
            find(&bare, &lines, None),
            Some(lines[0].rect.union(&lines[1].rect))
        );
        // A row split three ways, its ends further apart than one gap: the
        // spans join through the middle one (Neon review, #3282).
        let lines = [
            line(0.02, 0.10, "error[E0308]:"),
            line(0.17, 0.10, "mismatched"),
            line(0.30, 0.10, "types"),
        ];
        let whole = lines[0].rect.union(&lines[1].rect).union(&lines[2].rect);
        let types = named(&["types"], Some(NameKind::Error), None);
        assert_eq!(find(&types, &lines, None), Some(whole));
        assert_eq!(find(&bare, &lines, None), Some(whole));
        // A reader that dropped the error word (Windows drops rustc's
        // "error[E0308]:" whole): the named words still find the message,
        // but a bare "the error" finds nothing.
        let lines = [
            line(0.08, 0.06, "mismatched types"),
            line(0.02, 0.40, "error: aborting due to 1 previous error"),
        ];
        assert_eq!(find(&query, &lines, None), Some(lines[0].rect));
        assert_eq!(
            find(
                &named(&["types"], Some(NameKind::Error), None),
                &lines,
                None
            ),
            Some(lines[0].rect)
        );
        let only_message = [line(0.08, 0.06, "mismatched types")];
        assert_eq!(find(&bare, &only_message, None), None);
        // Two errors and nothing to choose between them: no mark.
        let lines = [
            line(0.02, 0.2, "error: first"),
            line(0.02, 0.6, "error: second"),
        ];
        assert_eq!(
            find(&named(&[], Some(NameKind::Error), None), &lines, None),
            None
        );
    }

    #[test]
    fn line_forty_is_its_gutter_number_and_the_code_beside_it() {
        let lines = [
            line(0.05, 0.40, "39"),
            line(0.10, 0.40, "let x = 1;"),
            line(0.05, 0.43, "40"),
            line(0.10, 0.43, "return x;"),
            line(0.6, 0.43, "Outline"),
        ];
        let query = NameQuery {
            line_number: Some(40),
            ..NameQuery::default()
        };
        assert_eq!(
            find(&query, &lines, None),
            Some(lines[2].rect.union(&lines[3].rect))
        );
        assert_eq!(query.spoken(), "line 40");
    }

    #[test]
    fn a_button_is_its_label_standing_apart_not_the_word_in_a_sentence() {
        let lines = [
            line(0.02, 0.5, "Last deploy failed 3 minutes ago."),
            buttons(0.8, 0.9, &["Cancel", "Save", "Deploy"]),
        ];
        let button = named(&["deploy"], Some(NameKind::Button), None);
        assert_eq!(find(&button, &lines, None), Some(lines[1].words[2].rect));
        // Without the kind word both are words that say deploy.
        assert_eq!(find(&named(&["deploy"], None, None), &lines, None), None);
        // Clear on its words, the button marks wherever the pointer is,
        // even right on the sentence's "deploy" (Mac check, #3282).
        let on_the_sentence = lines[0].words[1].rect.centre();
        assert_eq!(
            find(&button, &lines, Some(on_the_sentence)),
            Some(lines[1].words[2].rect)
        );
        assert_eq!(
            find(&button, &lines, Some((0.5, 0.5))),
            Some(lines[1].words[2].rect)
        );
        // A button named only in a sentence is under the floor.
        assert_eq!(find(&button, &lines[..1], None), None);
        // A label alone on its line stands apart.
        let lines = [line(0.4, 0.4, "Deploy")];
        assert_eq!(find(&button, &lines, None), Some(lines[0].rect));
    }

    #[test]
    fn a_file_name_is_found_without_its_extension() {
        let lines = [
            line(0.02, 0.2, "Release notes.txt"),
            line(0.02, 0.3, "deploy.sh"),
            line(0.02, 0.4, "notes"),
        ];
        let query = named(&["release", "notes"], None, None);
        assert_eq!(find(&query, &lines, None), Some(lines[0].rect));
        // Said whole, the extension still matches its folded word.
        assert_eq!(
            find(&named(&["deploysh"], None, None), &lines, None),
            Some(lines[1].rect)
        );
        // Bare "notes" is now in two places: no mark.
        assert_eq!(find(&named(&["notes"], None, None), &lines, None), None);
    }

    #[test]
    fn the_spoken_words_are_what_the_line_quotes() {
        assert_eq!(
            named(&["save"], Some(NameKind::Button), None).spoken(),
            "save"
        );
        assert_eq!(
            named(&[], Some(NameKind::Error), None).spoken(),
            "the error"
        );
    }

    /// Words read off real 1920×1080 screenshots (a terminal, a deploy
    /// log, an editor, a web page, a file list), OCR's misreads and all.
    fn fixture(name: &str) -> Vec<OcrLine> {
        let json = match name {
            "terminal" => include_str!("../tests/fixtures/point/terminal-error.words.json"),
            "log" => include_str!("../tests/fixtures/point/deploy-log.words.json"),
            "editor" => include_str!("../tests/fixtures/point/editor.words.json"),
            "browser" => include_str!("../tests/fixtures/point/browser.words.json"),
            "files" => include_str!("../tests/fixtures/point/files.words.json"),
            other => panic!("no fixture {other}"),
        };
        let doc: serde_json::Value = serde_json::from_str(json).unwrap();
        doc["lines"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|line| {
                let words = line
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|word| OcrWord {
                        text: word["text"].as_str().unwrap().to_string(),
                        rect: rect(
                            word["x"].as_f64().unwrap(),
                            word["y"].as_f64().unwrap(),
                            word["w"].as_f64().unwrap(),
                            word["h"].as_f64().unwrap(),
                        ),
                    })
                    .collect();
                OcrLine::from_words(words)
            })
            .collect()
    }

    /// The query a spoken phrase gives, through the real grammar.
    fn heard(phrase: &str) -> NameQuery {
        let phrases = crate::say_point::parse(phrase);
        match phrases.as_slice() {
            [
                crate::say_point::PointPhrase {
                    command: crate::say_point::PointCommand::Name { query, .. },
                    ..
                },
            ] => query.clone(),
            other => panic!("{phrase:?} is not one name: {other:?}"),
        }
    }

    /// Spoken phrase against a real screen: the word the mark must hold
    /// (and roughly where it is), or no mark.
    #[test]
    fn the_fixture_screens_table() {
        type Case = (
            &'static str,
            &'static str,
            Option<(f64, f64)>,
            Option<(&'static str, f64)>,
        );
        let table: &[Case] = &[
            // A web page: Save at the top and at the bottom right.
            ("browser", "the save button", None, None),
            (
                "browser",
                "the save button at the bottom",
                None,
                Some(("Save", 0.94)),
            ),
            (
                "browser",
                "the save button at the top",
                None,
                Some(("Save", 0.09)),
            ),
            (
                "browser",
                "the save button",
                Some((0.95, 0.93)),
                Some(("Save", 0.94)),
            ),
            (
                "browser",
                "the save button",
                Some((0.05, 0.1)),
                Some(("Save", 0.09)),
            ),
            // "Deploy" is a button and a word in "Last deploy failed".
            ("browser", "the deploy button", None, Some(("Deploy", 0.94))),
            ("browser", "where it says deploy", None, None),
            ("browser", "the frobnicate button", None, None),
            ("browser", "the docs link", None, Some(("Docs", 0.03))),
            // OCR read "Billing" as "Biling".
            ("browser", "the billing tab", None, Some(("Biling", 0.03))),
            // A deploy log with one error line near the bottom.
            ("log", "the error", None, Some(("error", 0.89))),
            (
                "log",
                "the error at the bottom",
                None,
                Some(("error", 0.89)),
            ),
            ("log", "the error at the top", None, None),
            (
                "log",
                "where it says connection refused",
                None,
                Some(("connection", 0.89)),
            ),
            // staging-2 is on the warning and the error line.
            ("log", "where it says staging", None, None),
            // rustc: several lines say error, so "the error" is not one.
            ("terminal", "the error", None, None),
            ("terminal", "the error at the top", None, None),
            (
                "terminal",
                "the mismatched types error",
                None,
                Some(("mismatched", 0.07)),
            ),
            (
                "terminal",
                "where it says could not compile",
                None,
                Some(("compile", 0.34)),
            ),
            // An editor with line numbers.
            ("editor", "line 38", None, Some(("38", 0.85))),
            ("editor", "line 10", None, Some(("10", 0.22))),
            // OCR misread line 40's number: no mark rather than a wrong one.
            ("editor", "line 40", None, None),
            (
                "editor",
                "where it says retries a deploy",
                None,
                Some(("Retries", 0.07)),
            ),
            // A file list: names said without their extensions.
            (
                "files",
                "where it says release notes",
                None,
                Some(("Release", 0.245)),
            ),
            (
                "files",
                "where it says readme",
                None,
                Some(("README.md", 0.225)),
            ),
            (
                "files",
                "where it says budget",
                None,
                Some(("budget", 0.135)),
            ),
            (
                "files",
                "where it says quarterly report",
                None,
                Some(("Quarterly", 0.21)),
            ),
        ];
        for (screen, phrase, pointer, expected) in table {
            let lines = fixture(screen);
            let found = find(&heard(phrase), &lines, *pointer);
            let label = format!("{screen}: {phrase:?} pointer {pointer:?}");
            match (found, expected) {
                (None, None) => {}
                (Some(rect), Some((text, y))) => {
                    let held = lines.iter().flat_map(|line| &line.words).any(|word| {
                        let (cx, cy) = word.rect.centre();
                        word.text == *text
                            && (cy - y).abs() < 0.03
                            && cx >= rect.x
                            && cx <= rect.right()
                            && cy >= rect.y
                            && cy <= rect.bottom()
                    });
                    assert!(held, "{label}: marked {rect:?}, not {text:?} near y {y}");
                }
                (found, expected) => panic!("{label}: found {found:?}, expected {expected:?}"),
            }
        }
    }

    #[test]
    fn read_text_buffers_are_wiped_in_place_and_redacted_in_debug() {
        let mut text = String::from("INVENTED-MARKER-7Q9K2X4M");
        let len = text.len();
        let cap = text.capacity();
        wipe_string(&mut text);
        assert!(text.is_empty());
        assert_eq!(text.capacity(), cap);
        // SAFETY: `0..len` in the spare capacity were initialized to zeroes by
        // `wipe_string` and have not been deallocated.
        let backing = unsafe { text.as_mut_vec().spare_capacity_mut() };
        assert!(
            backing[..len]
                .iter()
                .all(|slot| unsafe { slot.assume_init_read() } == 0)
        );

        let mut chars: Vec<char> = "INVENTED-CHARS-8P3N5V6W".chars().collect();
        let char_len = chars.len();
        let char_cap = chars.capacity();
        wipe_chars(&mut chars);
        assert!(chars.is_empty());
        assert_eq!(chars.capacity(), char_cap);
        // SAFETY: `0..char_len` in the spare capacity were initialized to `'\0'`
        // by `wipe_chars` and have not been deallocated.
        let backing_chars = chars.spare_capacity_mut();
        assert!(
            backing_chars[..char_len]
                .iter()
                .all(|slot| unsafe { slot.assume_init_read() } == '\0')
        );

        let word = OcrWord {
            text: "INVENTED-DEBUG-SECRET-3M6T9R2B".to_string(),
            rect: rect(0.1, 0.2, 0.3, 0.05),
        };
        assert!(!format!("{word:?}").contains("INVENTED-DEBUG-SECRET"));
        let ocr_line = OcrLine::from_words(vec![word]).unwrap();
        assert!(!format!("{ocr_line:?}").contains("INVENTED-DEBUG-SECRET"));
    }
}
