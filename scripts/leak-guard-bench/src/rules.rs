//! What counts as a secret (plan 282, "What counts as a secret"). Pure. In
//! pixels. The slice that builds the feature starts from this file.
//!
//! 1. **Shape**: public prefixes, private key blocks, a password in a URL.
//! 2. **Name**: a telling name, then `=`, `:` or a table gap, then a value.
//! 3. **Random**: a long string of mixed upper case, lower case and digits.
//!
//! A reader's mistakes are forgiven by folding look-alikes (`0`/`O`,
//! `1`/`l`/`I`) before a shape is looked for.

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Word {
    pub text: String,
    pub rect: Rect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Rule {
    Shape,
    Name,
    Random,
}

#[derive(Debug, Clone)]
pub struct Cover {
    pub rect: Rect,
    pub rule: Rule,
    pub text: String,
}

/// Everything read on one level, left to right, whatever line the reader put
/// it on: a name and its value are often read as two lines.
struct Row {
    text: String,
    /// For each char of `text`: its word and its place in that word.
    at: Vec<Option<(usize, usize)>>,
    words: Vec<Word>,
    y: f64,
    h: f64,
}

/// A gap wider than this many letters is a column's edge.
const GAP_LETTERS: f64 = 2.6;

fn letter(word: &Word) -> f64 {
    word.rect.w / word.text.chars().count().max(1) as f64
}

fn rows(lines: &[Vec<Word>]) -> Vec<Row> {
    let mut lines: Vec<&Vec<Word>> = lines.iter().filter(|line| !line.is_empty()).collect();
    let middle = |line: &[Word]| {
        line.iter().map(|w| w.rect.y + w.rect.h / 2.0).sum::<f64>() / line.len() as f64
    };
    let height = |line: &[Word]| line.iter().map(|w| w.rect.h).fold(0.0, f64::max);
    lines.sort_by(|a, b| middle(a).total_cmp(&middle(b)));
    let mut groups: Vec<(f64, f64, Vec<Word>)> = Vec::new();
    for line in lines {
        let (m, h) = (middle(line), height(line));
        match groups.last_mut() {
            Some((gm, gh, words)) if (m - *gm).abs() < 0.4 * h.min(*gh) => {
                words.extend(line.iter().cloned())
            }
            _ => groups.push((m, h, line.clone())),
        }
    }
    groups
        .into_iter()
        .map(|(_, _, mut words)| {
            words.sort_by(|a, b| a.rect.x.total_cmp(&b.rect.x));
            let (mut text, mut at) = (String::new(), Vec::new());
            for (index, word) in words.iter().enumerate() {
                if index > 0 {
                    let before = &words[index - 1];
                    let gap = word.rect.x - (before.rect.x + before.rect.w);
                    let spaces = if gap > GAP_LETTERS * letter(before).max(letter(word)) {
                        3
                    } else {
                        1
                    };
                    (0..spaces).for_each(|_| {
                        text.push(' ');
                        at.push(None);
                    });
                }
                for (place, c) in word.text.chars().enumerate() {
                    text.push(c);
                    at.push(Some((index, place)));
                }
            }
            let y = words.iter().map(|w| w.rect.y).fold(f64::MAX, f64::min);
            let bottom = words
                .iter()
                .map(|w| w.rect.y + w.rect.h)
                .fold(0.0, f64::max);
            Row {
                text,
                at,
                words,
                y,
                h: bottom - y,
            }
        })
        .collect()
}

impl Row {
    /// The box around chars `from..to`, half a letter larger on each side
    /// and a whole one where it starts or ends inside a word (its letters
    /// are placed by counting, which is only exact in a monospace font).
    fn rect(&self, from: usize, to: usize) -> Option<Rect> {
        let places: Vec<(usize, usize)> =
            self.at.get(from..to)?.iter().flatten().copied().collect();
        let (&(first, start), &(last, end)) = (places.first()?, places.last()?);
        let (a, b) = (&self.words[first], &self.words[last]);
        let (la, lb) = (letter(a), letter(b));
        let inside_end = end + 1 < b.text.chars().count();
        let left = a.rect.x + start as f64 * la - if start > 0 { la } else { la / 2.0 };
        let right = b.rect.x + (end + 1) as f64 * lb + if inside_end { lb } else { lb / 2.0 };
        let (mut top, mut bottom) = (f64::MAX, 0.0_f64);
        for word in &self.words[first..=last] {
            top = top.min(word.rect.y);
            bottom = bottom.max(word.rect.y + word.rect.h);
        }
        let pad = (bottom - top) * 0.15;
        Some(Rect {
            x: left,
            y: top - pad,
            w: right - left,
            h: bottom - top + 2.0 * pad,
        })
    }

    fn slice(&self, from: usize, to: usize) -> String {
        self.text.chars().skip(from).take(to - from).collect()
    }
}

/// Look-alikes as one letter; one char in, one char out.
fn fold(c: char) -> char {
    match c {
        '0' | 'O' | 'o' => 'o',
        '1' | 'I' | 'l' | '|' | 'i' | 'L' | '!' => 'l',
        '—' | '–' | '−' => '-',
        c => c.to_ascii_lowercase(),
    }
}

fn of(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a pattern")
}

/// Shapes, on folded text. What follows the prefix is taken by `run_end`.
static SHAPES: LazyLock<Regex> = LazyLock::new(|| {
    of(concat!(
        r"(?:^|[^a-z0-9])(?P<s>",
        r"s ?k ?[-_ ] ?(?:proj|ant|svcacct|or|llve|test)[-_ ]?[a-z0-9]{4}",
        r"|s ?k-[a-z0-9]{16}",
        r"|rk[-_ ]{1,2}(?:llve|test)[-_ ]?[a-z0-9]{4}",
        r"|whsec[-_ ][a-z0-9+/]{8}",
        r"|gh[pousr][-_ ][a-z0-9]{8}|glthub[-_ ]pat[-_ ][a-z0-9]{6}|glpat-[a-z0-9]{6}",
        r"|(?:akla|asla)[a-z0-9]{10}",
        r"|alza[a-z0-9_-]{16}",
        r"|xox[abprs][- ][a-z0-9-]{8}|xapp-[a-z0-9-]{8}",
        r"|npm_[a-z0-9]{16}|hf_[a-z0-9]{16}|dop_vl_[a-z0-9]{16}|sg\.[a-z0-9_-]{16}",
        r"|eyj[a-z0-9_-]{12}",
        r"|[mno][a-z0-9_-]{22,27}\.[a-z0-9_-]{6}\.[a-z0-9_-]{26,}",
        r")"
    ))
});
static URL_PASSWORD: LazyLock<Regex> =
    LazyLock::new(|| of(r"[a-z+]{2,}: ?//[^\s:/@]*:(?P<v>[^\s@/]{3,}) ?@"));
static BLOCK_START: LazyLock<Regex> = LazyLock::new(|| of(r"begln [a-z ]*prlvate key"));
static BLOCK_END: LazyLock<Regex> = LazyLock::new(|| of(r"end [a-z ]*prlvate key"));

/// A telling name right before its value.
static NAME: LazyLock<Regex> = LazyLock::new(|| {
    of(concat!(
        r"(?i)(?:",
        r"[a-z0-9_]*(?:secret|token|password|passwd|passphrase|passcode|credentials?|api[-_ ]?key|apikey|private[-_ ]?key|access[-_ ]?key|secret[-_ ]?key|auth[-_ ]?key|encryption[-_ ]?key|signing[-_ ]?key)",
        r"|[a-z0-9_]*[_-]pass|\bpass|\bpwd|[a-z0-9]+_pwd",
        r"|(?-i:[A-Z][A-Z0-9_]*_KEY)",
        r")(?P<q>['\x22\x60\]]{0,2})(?P<sep> ?(?:=>|:=|[=:]) ?| {3})(?P<open>['\x22\x60(]{0,2})"
    ))
});
static BEARER: LazyLock<Regex> =
    LazyLock::new(|| of(r"(?i)\b(?:bearer|basic)\s+(?P<v>[a-z0-9_\-.+/=]{12,})"));

/// Values that name something instead of being it.
static NOT_A_VALUE: LazyLock<Regex> = LazyLock::new(|| {
    of(concat!(
        r"(?i)^(?:string|number|boolean|bool|null|none|undefined|true|false|void|any|unknown|object|str|int|bytes|optional|option|vec|secretstr|required|text|hidden|input",
        r"|await|new|this|self|async|function|return|typeof|process|env|import|config|settings|props|args|params|req|res|ctx|state|use[A-Z]",
        r"|your|my[-_]|example|sample|placeholder|change[-_ ]?me|redacted|insert|enter|todo|xxx|\*|•|●|\.\.\.|…|<|\$|\{|\[|%|&|@|#\{|\()"
    ))
});
/// A property, a call or a path: `row.id`, `getToken(`, `crate::x`.
static CODE: LazyLock<Regex> =
    LazyLock::new(|| of(r"^[A-Za-z_$][\w$]*(?:\.[A-Za-z_$][\w$]*)+[,;)]*$|\(|::|\)\)|\?\."));

/// How often the kind of letter changes, per letter. About 0.6 in a random
/// string, about 0.25 in a camel-case name.
fn restless(text: &str) -> f64 {
    let kind = |c: char| {
        if c.is_ascii_uppercase() {
            0
        } else if c.is_ascii_lowercase() {
            1
        } else if c.is_ascii_digit() {
            2
        } else {
            3
        }
    };
    let kinds: Vec<u8> = text.chars().map(kind).filter(|k| *k < 3).collect();
    if kinds.len() < 2 {
        return 0.0;
    }
    kinds.windows(2).filter(|w| w[0] != w[1]).count() as f64 / (kinds.len() - 1) as f64
}

fn mixed(text: &str) -> usize {
    let kinds: [fn(char) -> bool; 3] = [
        |c| c.is_ascii_lowercase(),
        |c| c.is_ascii_uppercase(),
        |c| c.is_ascii_digit(),
    ];
    kinds.iter().filter(|kind| text.chars().any(*kind)).count()
}

fn token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || "_-+/=.~|—–".contains(c)
}

fn random(word: &str) -> bool {
    let body = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    let len = body.chars().count();
    len >= 20
        && body.chars().all(|c| token_char(c) && c != '.')
        && !body.contains("//")
        && mixed(body) == 3
        && match body.chars().filter(char::is_ascii_digit).count() {
            0 | 1 => false,
            // A few digits also happen in long names: `WindowsD3d11MediaRole`.
            2 | 3 => restless(body) >= 0.5,
            _ => restless(body) >= 0.4,
        }
}

/// Where a run of token letters from `from` ends. A reader puts a space into a
/// long string now and then, so the next word belongs to it when it looks like
/// more of the same.
fn run_end(text: &[char], from: usize) -> usize {
    let mut end = from;
    loop {
        while end < text.len() && token_char(text[end]) {
            end += 1;
        }
        if end + 1 >= text.len() || text[end] != ' ' || text[end + 1] == ' ' {
            return end;
        }
        let next: String = text[end + 1..].iter().take_while(|c| **c != ' ').collect();
        let more = next.chars().count() >= 4
            && next.chars().all(token_char)
            && mixed(&next) >= 2
            && restless(&next) >= 0.3;
        if !more {
            return end;
        }
        end += 1;
    }
}

/// Where a value after a name ends: at its closing quote, at a column's edge,
/// or at the end of the row. A little too much is better than a letter left.
fn value_end(text: &[char], from: usize, open: Option<char>) -> usize {
    let mut end = from;
    while end < text.len() {
        if Some(text[end]) == open || text[end..].starts_with(&[' ', ' ', ' ']) {
            break;
        }
        end += 1;
    }
    end
}

fn value_is_secret(value: &str, sep: &str, quoted: bool) -> bool {
    let first = value
        .split(' ')
        .next()
        .unwrap_or_default()
        .trim_end_matches([',', ';', ')', '\'', '"', '`']);
    let len = first.chars().count();
    if len < 6
        || NOT_A_VALUE.is_match(first)
        || CODE.is_match(value.split(' ').next().unwrap_or_default())
    {
        return false;
    }
    if first
        .chars()
        .all(|c| c.is_ascii_digit() || c == '.' || c == ',')
    {
        return len >= 8;
    }
    if sep.trim().is_empty() {
        // Only a gap: a table, or two things that happen to stand in a row.
        return mixed(first) >= 2
            && first.chars().any(|c| c.is_ascii_digit())
            && !first.contains("://");
    }
    if quoted {
        return !value
            .trim_matches(['\'', '"', '`', ',', ';', ' '])
            .contains(' ');
    }
    // Unquoted after a colon, a plain word is most likely a type or prose.
    sep.contains('=') || mixed(first) >= 2 || first.chars().any(|c| !c.is_ascii_alphanumeric())
}

struct Found {
    row: usize,
    from: usize,
    to: usize,
    rule: Rule,
}

pub fn covers(lines: &[Vec<Word>]) -> Vec<Cover> {
    let rows = rows(lines);
    let mut found: Vec<Found> = Vec::new();
    let mut block = false;
    for (index, row) in rows.iter().enumerate() {
        let text: Vec<char> = row.text.chars().collect();
        let folded: String = text.iter().map(|c| fold(*c)).collect();
        // Folded text has a char for each char; the patterns' offsets are
        // bytes, so count.
        let place = |hay: &str, byte: usize| hay[..byte].chars().count();
        let mut add = |from: usize, to: usize, rule: Rule| {
            if to > from {
                found.push(Found {
                    row: index,
                    from,
                    to,
                    rule,
                });
            }
        };
        let starts = BLOCK_START.is_match(&folded);
        if block || starts {
            let ends = BLOCK_END.is_match(&folded);
            let long = row.words.iter().any(|w| w.text.chars().count() >= 16);
            if (long && !starts && !ends) || (starts && text.len() > 60) {
                add(0, text.len(), Rule::Shape);
            }
            block = !ends && (starts || long);
        }
        for hit in SHAPES.captures_iter(&folded) {
            let shape = hit.name("s").expect("s");
            let from = place(&folded, shape.start());
            add(
                from,
                run_end(&text, place(&folded, shape.end())),
                Rule::Shape,
            );
        }
        for hit in URL_PASSWORD.captures_iter(&row.text.to_lowercase()) {
            let value = hit.name("v").expect("v");
            let hay = row.text.to_lowercase();
            if !NOT_A_VALUE.is_match(value.as_str()) {
                add(
                    place(&hay, value.start()),
                    place(&hay, value.end()),
                    Rule::Shape,
                );
            }
        }
        for hit in BEARER.captures_iter(&row.text) {
            let value = hit.name("v").expect("v");
            if mixed(value.as_str()) >= 2 {
                let from = place(&row.text, value.start());
                add(from, run_end(&text, from), Rule::Name);
            }
        }
        for hit in NAME.captures_iter(&row.text) {
            let open = hit
                .name("open")
                .expect("open")
                .as_str()
                .chars()
                .last()
                .filter(|c| *c != '(');
            let from = place(&row.text, hit.get(0).expect("all").end());
            let to = value_end(&text, from, open);
            let value: String = text[from..to].iter().collect();
            if value_is_secret(&value, &hit["sep"], open.is_some()) {
                add(from, to, Rule::Name);
            }
        }
        // Rule 3 looks at each string, without the name or quote before it.
        let mut at = 0_usize;
        for word in row
            .text
            .split([' ', '=', ':', '\'', '"', '`', '(', ')', ',', ';', '@'])
        {
            let len = word.chars().count();
            let near: String = text[at.saturating_sub(12)..at]
                .iter()
                .collect::<String>()
                .to_lowercase();
            if random(word)
                && !word.starts_with("sha")
                && !near.contains("sha")
                && !row.text.contains("base64")
            {
                add(at, at + len, Rule::Random);
            }
            at += len + 1;
        }
    }
    merge(&mut found);
    wrapped(&rows, &mut found);
    found
        .iter()
        .filter_map(|f| {
            Some(Cover {
                rect: rows[f.row].rect(f.from, f.to)?,
                rule: f.rule,
                text: rows[f.row].slice(f.from, f.to),
            })
        })
        .collect()
}

/// Two rules often find the same secret: one cover for it.
fn merge(found: &mut Vec<Found>) {
    found.sort_by_key(|f| (f.row, f.from));
    found.dedup_by(|next, last| {
        let same = next.row == last.row && next.from <= last.to;
        if same {
            last.to = last.to.max(next.to);
        }
        same
    });
}

/// A secret that runs to the edge of its column goes on in the next row.
fn wrapped(rows: &[Row], found: &mut Vec<Found>) {
    let mut index = 0;
    while index < found.len() {
        let (row, to, rule) = (found[index].row, found[index].to, found[index].rule);
        index += 1;
        let this = &rows[row];
        let Some(rect) = this.rect(found[index - 1].from, to) else {
            continue;
        };
        // Only when nothing but a closing mark follows in its column.
        if this
            .text
            .chars()
            .skip(to)
            .take(3)
            .any(|c| c != ' ' && !"'\"`,;)".contains(c))
        {
            continue;
        }
        let Some(next) = rows.get(row + 1) else {
            continue;
        };
        if next.y - this.y > 1.75 * this.h {
            continue;
        }
        let right = rect.x + rect.w;
        let edge = rows[row.saturating_sub(8)..(row + 9).min(rows.len())]
            .iter()
            .flat_map(|r| &r.words)
            .map(|w| w.rect.x + w.rect.w)
            .filter(|x| *x < right + 0.35 * rect.w.max(this.h * 8.0))
            .fold(0.0, f64::max);
        let near_edge = right >= edge - 3.0 * this.h;
        let text: Vec<char> = next.text.chars().collect();
        let end = text.iter().position(|c| *c == ' ').unwrap_or(text.len());
        let alone = end == text.len() || text[end..].starts_with(&[' ', ' ', ' ']);
        let more = end >= 2
            && text[..end]
                .iter()
                .all(|c| token_char(*c) || "'\"`,;".contains(*c));
        let word: String = text[..end].iter().collect();
        let named = word.contains('=')
            && !word
                .trim_end_matches(['=', '\'', '"', ',', ';'])
                .chars()
                .all(|c| c != '=');
        // `Copy` under a key is a button, not the key's last letters.
        let plain = word.chars().skip(1).all(|c| c.is_ascii_lowercase()) && end > 3;
        let same_kind =
            !plain && (mixed(&word) >= 2 || word.chars().any(|c| c.is_ascii_digit()) || end <= 8);
        let known = found.iter().any(|f| f.row == row + 1 && f.from == 0);
        if near_edge && alone && more && !named && same_kind && !known {
            found.push(Found {
                row: row + 1,
                from: 0,
                to: end,
                rule,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Words 10 px a letter, 20 px high, one row a line.
    fn page(lines: &[&str]) -> Vec<Vec<Word>> {
        lines
            .iter()
            .enumerate()
            .map(|(row, line)| {
                let mut x = 0.0;
                let mut words = Vec::new();
                for word in line.split(' ') {
                    let w = word.chars().count() as f64 * 10.0;
                    if !word.is_empty() {
                        words.push(Word {
                            text: word.into(),
                            rect: Rect {
                                x,
                                y: row as f64 * 30.0,
                                w,
                                h: 20.0,
                            },
                        });
                    }
                    x += w + 10.0;
                }
                words
            })
            .collect()
    }

    fn hidden(lines: &[&str]) -> Vec<String> {
        covers(&page(lines)).into_iter().map(|c| c.text).collect()
    }

    // Put together here, so nothing shaped like a key stands in the file.
    fn key() -> String {
        ["sk", "-proj-", "Q7xT2mVb9KcR4dLw8NfZ1hYp"].concat()
    }

    #[test]
    fn known_shapes_are_found_through_a_readers_mistakes() {
        let slack = ["X0", "xb-612030387213-501359087793-179Symu18U48u0Wc"].concat();
        assert_eq!(hidden(&[&format!("KEY {}", key())]), [key()]);
        assert_eq!(hidden(&[&format!("SLACK_B0T {slack}")]), [slack]);
        let split = ["AI", "zaH3y7Kd2mQp9Rt5Wx8Bn ywzRb8BodGgJrln4"].concat();
        assert_eq!(hidden(&[&format!("// old one: {split}")]), [split]);
    }

    #[test]
    fn a_name_gives_its_value_away() {
        assert_eq!(hidden(&["DB_PASSWORD=plumriver482"]), ["plumriver482"]);
        assert_eq!(hidden(&["SMTP_PASS=\"reyagpen\""]), ["reyagpen"]);
        assert_eq!(
            hidden(&["  \"clientSecret\": \"river-lamp-20\","]),
            ["river-lamp-20"]
        );
        assert_eq!(hidden(&["Client secret    k3Vd82LmQ0sT"]), ["k3Vd82LmQ0sT"]);
    }

    #[test]
    fn a_name_and_value_read_as_two_lines_are_one_row() {
        let mut lines = page(&["secret_key"]);
        let value = Word {
            text: "NxXqDdHh4iCW".into(),
            rect: Rect {
                x: 200.0,
                y: 1.0,
                w: 120.0,
                h: 20.0,
            },
        };
        lines.insert(0, vec![value]);
        assert_eq!(covers(&lines).len(), 1);
    }

    #[test]
    fn a_wrapped_value_is_hidden_to_its_last_letter() {
        let (head, tail) = (&key()[..22], &key()[22..]);
        let lines = [
            format!("OPENAI_API_KEY={head}"),
            tail.to_string(),
            "PORT=3000".to_string(),
        ];
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        assert_eq!(hidden(&lines), [head, tail]);
    }

    #[test]
    fn look_alikes_are_left_alone() {
        for line in [
            "OPENAI_API_KEY=your-key-here",
            "const token = await getToken(session.user.id)",
            "type Props = { token: string; password: string }",
            "apiKey: process.env.OPENAI_API_KEY,",
            "commit 3f2a9c41d07be6581fa94c20b7d3e8516ca0927b",
            "\"integrity\": \"sha512-Q7xT2mVb9KcR4dLw8NfZ1hYpQ7xT2mVb9KcR4dLw8Nf==\"",
            "secretsManagerClientConfigurationBuilder.withRegion(EU_WEST_1)",
            "max_tokens: 4096,",
            "KEYBOARD_LAYOUT=us-international",
            "password: row.password,",
            "pub struct WindowsD3d11MediaRoleHandle {",
        ] {
            assert_eq!(hidden(&[line]), Vec::<String>::new(), "{line}");
        }
    }
}
