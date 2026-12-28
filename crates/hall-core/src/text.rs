//! Text that people and agents wrote, made safe for a terminal and for a card.

/// Show control signs and hidden signs as codes. A line break is a control sign.
pub fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for (c, is_hidden) in signs(text) {
        push(&mut escaped, c, is_hidden);
    }
    escaped
}

fn push(text: &mut String, c: char, is_hidden: bool) {
    if is_hidden {
        text.extend(c.escape_unicode());
    } else {
        text.push(c);
    }
}

/// Each sign, and if it prints as a code.
fn signs(text: &str) -> impl Iterator<Item = (char, bool)> {
    let mut chars = text.chars().peekable();
    let mut left = [None; 3];
    std::iter::from_fn(move || {
        let c = chars.next()?;
        let is_hidden = hidden(c, left, chars.peek().copied());
        left = [Some(c), left[0], left[1]];
        Some((c, is_hidden))
    })
}

/// `left` holds the last three signs before `c`, the nearest one first.
fn hidden(c: char, left: [Option<char>; 3], next: Option<char>) -> bool {
    match c {
        '\u{200c}' | '\u{200d}' => {
            let script = left[0].and_then(join_script);
            let joins_letters = script.is_some() && script == next.and_then(join_script);
            let joins_emoji =
                c == '\u{200d}' && next.is_some_and(emoji) && emoji_before_joiner(left);
            !(joins_letters || joins_emoji)
        }
        '\u{fe0e}' | '\u{fe0f}' => {
            !left[0].is_some_and(|c: char| c.is_ascii_digit() || matches!(c, '#' | '*') || emoji(c))
        }
        _ => {
            c.is_control()
                || matches!(c,
                '\u{00ad}' | '\u{034f}' | '\u{061c}' | '\u{115f}'..='\u{1160}' | '\u{17b4}'..='\u{17b5}'
                | '\u{180b}'..='\u{180f}' | '\u{200b}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0d}' | '\u{feff}' | '\u{ffa0}'
                | '\u{fff0}'..='\u{fffb}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}'
                | '\u{e0000}'..='\u{e0fff}')
        }
    }
}

fn emoji_before_joiner(left: [Option<char>; 3]) -> bool {
    let [last, before, first] = left;
    let base = match last {
        Some('\u{1f3fb}'..='\u{1f3ff}') if before == Some('\u{fe0f}') => first,
        Some('\u{1f3fb}'..='\u{1f3ff}' | '\u{fe0f}') => before,
        _ => last,
    };
    base.is_some_and(emoji)
}

// The emoji ranges used for joiners and variation selectors.
fn emoji(c: char) -> bool {
    matches!(c as u32,
        0x00a9 | 0x00ae | 0x203c | 0x2049 | 0x2122 | 0x2139 | 0x2194..=0x2199 | 0x21a9..=0x21aa
        | 0x231a..=0x231b | 0x2328 | 0x23cf | 0x23e9..=0x23f3 | 0x23f8..=0x23fa | 0x24c2
        | 0x25aa..=0x25ab | 0x25b6 | 0x25c0 | 0x25fb..=0x25fe | 0x2600..=0x2604 | 0x260e | 0x2611
        | 0x2614..=0x2615 | 0x2618 | 0x261d | 0x2620 | 0x2622..=0x2623 | 0x2626 | 0x262a | 0x262e..=0x262f
        | 0x2638..=0x263a | 0x2640 | 0x2642 | 0x2648..=0x2653 | 0x265f..=0x2660 | 0x2663 | 0x2665..=0x2666
        | 0x2668 | 0x267b | 0x267e..=0x267f | 0x2692..=0x2697 | 0x2699 | 0x269b..=0x269c | 0x26a0..=0x26a1
        | 0x26a7 | 0x26aa..=0x26ab | 0x26b0..=0x26b1 | 0x26bd..=0x26be | 0x26c4..=0x26c5 | 0x26c8
        | 0x26ce..=0x26cf | 0x26d1 | 0x26d3..=0x26d4 | 0x26e9..=0x26ea | 0x26f0..=0x26f5 | 0x26f7..=0x26fa
        | 0x26fd | 0x2702 | 0x2705 | 0x2708..=0x270d | 0x270f | 0x2712 | 0x2714 | 0x2716 | 0x271d | 0x2721
        | 0x2728 | 0x2733..=0x2734 | 0x2744 | 0x2747 | 0x274c | 0x274e | 0x2753..=0x2755 | 0x2757
        | 0x2763..=0x2764 | 0x2795..=0x2797 | 0x27a1 | 0x27b0 | 0x27bf | 0x2934..=0x2935 | 0x2b05..=0x2b07
        | 0x2b1b..=0x2b1c | 0x2b50 | 0x2b55 | 0x3030 | 0x303d | 0x3297 | 0x3299 | 0x1f004 | 0x1f0cf
        | 0x1f170..=0x1f171 | 0x1f17e..=0x1f17f | 0x1f18e | 0x1f191..=0x1f19a | 0x1f1e6..=0x1f1ff
        | 0x1f201..=0x1f202 | 0x1f21a | 0x1f22f | 0x1f232..=0x1f23a | 0x1f250..=0x1f251
        | 0x1f300..=0x1f3fa | 0x1f400..=0x1f6ff | 0x1f7e0..=0x1f7eb | 0x1f7f0 | 0x1f90c..=0x1f9ff
        | 0x1fa70..=0x1faff)
}

// Match letters and viramas by script. Exclude other marks and digits.
fn join_script(c: char) -> Option<u8> {
    Some(match c as u32 {
        0x0620..=0x063f
        | 0x0641..=0x064a
        | 0x066e..=0x066f
        | 0x0671..=0x06d3
        | 0x06d5
        | 0x06e5..=0x06e6
        | 0x06ee..=0x06ef
        | 0x06fa..=0x06fc
        | 0x06ff
        | 0x0750..=0x077f
        | 0x0870..=0x0887
        | 0x0889..=0x088f
        | 0x08a0..=0x08c8
        | 0xfb50..=0xfbb1
        | 0xfbd3..=0xfd3d
        | 0xfd50..=0xfd8f
        | 0xfd92..=0xfdc7
        | 0xfdf0..=0xfdfb
        | 0xfe70..=0xfe74
        | 0xfe76..=0xfefc => 0, // Arabic
        0x0710 | 0x0712..=0x072f | 0x074d..=0x074f | 0x0860..=0x086a => 1, // Syriac
        0x1820..=0x1878 | 0x1880..=0x1884 | 0x1887..=0x18a8 | 0x18aa => 2, // Mongolian
        0x0904..=0x0939 | 0x093d | 0x094d | 0x0950 | 0x0958..=0x0961 | 0x0971..=0x097f => 3, // Devanagari
        0x0980
        | 0x0985..=0x098c
        | 0x098f..=0x0990
        | 0x0993..=0x09a8
        | 0x09aa..=0x09b0
        | 0x09b2
        | 0x09b6..=0x09b9
        | 0x09bd
        | 0x09cd..=0x09ce
        | 0x09dc..=0x09dd
        | 0x09df..=0x09e1
        | 0x09f0..=0x09f1
        | 0x09fc => 4, // Bengali
        0x0a05..=0x0a0a
        | 0x0a0f..=0x0a10
        | 0x0a13..=0x0a28
        | 0x0a2a..=0x0a30
        | 0x0a32..=0x0a33
        | 0x0a35..=0x0a36
        | 0x0a38..=0x0a39
        | 0x0a4d
        | 0x0a59..=0x0a5c
        | 0x0a5e
        | 0x0a72..=0x0a74 => 5, // Gurmukhi
        0x0a85..=0x0a8d
        | 0x0a8f..=0x0a91
        | 0x0a93..=0x0aa8
        | 0x0aaa..=0x0ab0
        | 0x0ab2..=0x0ab3
        | 0x0ab5..=0x0ab9
        | 0x0abd
        | 0x0acd
        | 0x0ad0
        | 0x0ae0..=0x0ae1
        | 0x0af9 => 6, // Gujarati
        0x0b05..=0x0b0c
        | 0x0b0f..=0x0b10
        | 0x0b13..=0x0b28
        | 0x0b2a..=0x0b30
        | 0x0b32..=0x0b33
        | 0x0b35..=0x0b39
        | 0x0b3d
        | 0x0b4d
        | 0x0b5c..=0x0b5d
        | 0x0b5f..=0x0b61
        | 0x0b71 => 7, // Oriya
        0x0b83
        | 0x0b85..=0x0b8a
        | 0x0b8e..=0x0b90
        | 0x0b92..=0x0b95
        | 0x0b99..=0x0b9a
        | 0x0b9c
        | 0x0b9e..=0x0b9f
        | 0x0ba3..=0x0ba4
        | 0x0ba8..=0x0baa
        | 0x0bae..=0x0bb9
        | 0x0bcd
        | 0x0bd0 => 8, // Tamil
        0x0c05..=0x0c0c
        | 0x0c0e..=0x0c10
        | 0x0c12..=0x0c28
        | 0x0c2a..=0x0c39
        | 0x0c3d
        | 0x0c4d
        | 0x0c58..=0x0c5a
        | 0x0c5d
        | 0x0c60..=0x0c61 => 9, // Telugu
        0x0c80
        | 0x0c85..=0x0c8c
        | 0x0c8e..=0x0c90
        | 0x0c92..=0x0ca8
        | 0x0caa..=0x0cb3
        | 0x0cb5..=0x0cb9
        | 0x0cbd
        | 0x0ccd
        | 0x0cdd..=0x0cde
        | 0x0ce0..=0x0ce1
        | 0x0cf1..=0x0cf2 => 10, // Kannada
        0x0d04..=0x0d0c
        | 0x0d0e..=0x0d10
        | 0x0d12..=0x0d3a
        | 0x0d3d
        | 0x0d4d..=0x0d4e
        | 0x0d54..=0x0d56
        | 0x0d5f..=0x0d61
        | 0x0d7a..=0x0d7f => 11, // Malayalam
        0x0d85..=0x0d96 | 0x0d9a..=0x0db1 | 0x0db3..=0x0dbb | 0x0dbd | 0x0dc0..=0x0dc6 | 0x0dca => {
            12
        } // Sinhala
        _ => return None,
    })
}

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    iter::Peekable,
};

use crate::entry::{Author, EntryNo};

pub fn print(entry: EntryNo, author: Author, text: &str) -> String {
    let mark = format!("{entry} {author} | ");
    let mut printed = String::new();
    for (n, line) in text.split('\n').enumerate() {
        if n != 0 {
            printed.push('\n');
        }
        printed.push_str(&mark);
        printed.push_str(&escape(line));
    }
    printed
}

/// The largest number of signs of a text in a short view.
const BRIEF: usize = 100;

/// The first line of a text that is not blank, behind its mark. It says if more follows.
pub fn print_brief(entry: EntryNo, author: Author, text: &str) -> String {
    format!("{entry} {author} | {}", brief(text))
}

/// Format text behind a mark on every row. Each row has at most 78 signs.
pub fn rows(text: &str, whole: bool) -> String {
    const WIDTH: usize = 76;
    let shown = if whole { escape(text) } else { brief(text) };
    let mut marked = String::new();
    for (n, c) in shown.chars().enumerate() {
        if n.is_multiple_of(WIDTH) {
            if n != 0 {
                marked.push('\n');
            }
            marked.push_str("> ");
        }
        marked.push(c);
    }
    if !marked.is_empty() {
        marked.push('\n');
    }
    marked
}

pub(crate) fn brief(text: &str) -> String {
    let mut lines = text.split('\n').filter(|line| !line.trim().is_empty());
    let line = lines.next().unwrap_or_default();
    let mut is_cut = lines.next().is_some();
    let mut shown = String::new();
    let mut size = 0;
    // The last place where a cut splits no sign.
    let mut end = 0;
    let mut signs = signs(line).peekable();
    while let Some((c, is_hidden)) = signs.next() {
        size += if is_hidden {
            c.escape_unicode().len()
        } else {
            1
        };
        if size > BRIEF {
            shown.truncate(end);
            is_cut = true;
            break;
        }
        push(&mut shown, c, is_hidden);
        let is_joined = matches!(signs.peek(), Some(&(next, false)) if joins_left(next));
        if !is_joined && (is_hidden || !matches!(c, '\u{200c}' | '\u{200d}')) {
            end = shown.len();
        }
    }
    if is_cut {
        shown.push_str(" [...]");
    }
    shown
}

/// The sign changes the one before it: a joiner, a selector, a skin tone or an accent.
fn joins_left(c: char) -> bool {
    matches!(c, '\u{200c}' | '\u{200d}' | '\u{fe0e}' | '\u{fe0f}' | '\u{1f3fb}'..='\u{1f3ff}' | '\u{300}'..='\u{36f}')
}

/// The largest number that a vote takes.
pub(crate) const MOST_NUMBER: u64 = 1_000_000_000_000;
/// The largest number of lines of one text.
pub(crate) const MOST_LINES: usize = 8;

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Text<'a>(&'a str);

impl fmt::Debug for Text<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Text(..)")
    }
}

impl<'a> Text<'a> {
    pub fn parse(text: &'a str, max: usize) -> Result<Self, AnswerError> {
        check_secrets([(Field::Answer, text)])?;
        let text = Self::from_checked(strip_eol(text))?;
        text.check_limit(max)?;
        Ok(text)
    }

    fn from_checked(text: &'a str) -> Result<Self, AnswerError> {
        if text.trim().is_empty() {
            return Err(Fault::NoText.into());
        }
        if text.split('\n').take(MOST_LINES + 1).count() > MOST_LINES {
            return Err(AnswerError::TooManyLines);
        }
        Ok(Self(text))
    }

    pub fn check_limit(self, max: usize) -> Result<(), AnswerError> {
        let lines = self.0.split('\n').map(|line| escape(line).chars().count());
        let size = lines.sum::<usize>() + self.0.matches('\n').count();
        if size > max {
            return Err(AnswerError::TooLong { size, max });
        }
        Ok(())
    }

    pub fn as_str(self) -> &'a str {
        self.0
    }
}

/// A to Z, then AA to ZZ. The order of the fields puts Z before AA.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct OptionId {
    first: Option<u8>,
    last: u8,
}

impl serde::Serialize for OptionId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> serde::Deserialize<'de> for OptionId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = <String as serde::Deserialize>::deserialize(deserializer)?;
        Self::parse(&value)
            .ok_or_else(|| serde::de::Error::custom("An option is one or two capital letters."))
    }
}

impl OptionId {
    /// The letters of the option at this place in the list. The first place is 0.
    pub fn new(index: usize) -> Option<Self> {
        let letter = |n| (b'A'..=b'Z').nth(n);
        let first = match index / 26 {
            0 => None,
            n => Some(letter(n - 1)?),
        };
        Some(Self {
            first,
            last: letter(index % 26)?,
        })
    }

    pub fn parse(token: &str) -> Option<Self> {
        let (first, last) = match *token.as_bytes() {
            [last] => (None, last),
            [first, last] => (Some(first), last),
            _ => return None,
        };
        token
            .bytes()
            .all(|letter| letter.is_ascii_uppercase())
            .then_some(Self { first, last })
    }
}

/// Two or more options that a reader takes as one, for example `C=D`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Join(Vec<OptionId>);

impl Join {
    /// The order of the letters plays no role.
    pub fn parse(text: &str) -> Option<Self> {
        Self::new(
            text.split('=')
                .map(OptionId::parse)
                .collect::<Option<_>>()?,
        )
    }

    pub(crate) fn new(mut options: Vec<OptionId>) -> Option<Self> {
        options.sort_unstable();
        (options.len() > 1).then_some(Self(options))
    }

    pub fn options(&self) -> &[OptionId] {
        &self.0
    }
}

impl fmt::Display for Join {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let letters: Vec<_> = self.0.iter().map(ToString::to_string).collect();
        f.write_str(&letters.join("="))
    }
}

impl serde::Serialize for Join {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> serde::Deserialize<'de> for Join {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = <String as serde::Deserialize>::deserialize(deserializer)?;
        Self::parse(&value)
            .ok_or_else(|| serde::de::Error::custom("A join is two or more letters, such as C=D."))
    }
}

impl fmt::Display for OptionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(first) = self.first {
            write!(f, "{}", char::from(first))?;
        }
        write!(f, "{}", char::from(self.last))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Target {
    Option(OptionId),
    Entry(EntryNo),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Part<'a> {
    pub to: Option<Target>,
    pub because: Vec<EntryNo>,
    pub text: Text<'a>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Answer<'a> {
    Pass,
    Texts {
        kind: &'a str,
        parts: Vec<Part<'a>>,
    },
    Score {
        /// Empty if the list of scores has no first word.
        kind: &'a str,
        scores: BTreeMap<OptionId, i16>,
        because: Vec<EntryNo>,
        /// The groups of options that the voter names as the same, by their first letters.
        same: Vec<Join>,
        reason: Text<'a>,
    },
    Number {
        kind: &'a str,
        value: u64,
        because: Vec<EntryNo>,
        reason: Text<'a>,
    },
    Pick {
        kind: &'a str,
        option: Option<OptionId>,
        because: Vec<EntryNo>,
        reason: Text<'a>,
    },
}

pub enum AnswerInput<'a> {
    Cli { head: &'a [&'a str], body: &'a str },
    Relay(&'a str),
}

pub struct CheckedAnswer<'a>(AnswerInput<'a>);

const MAX_BYTES: usize = 1024 * 1024;

/// A pass, a pure score or a pure number needs no text.
pub fn body_optional(head: &[&str]) -> bool {
    matches!(
        parse_answer(head.iter().copied(), "", true),
        Ok(Answer::Pass | Answer::Score { .. } | Answer::Number { .. })
    )
}

impl<'a> AnswerInput<'a> {
    // Refuse secret forms before any check of the code or of the answer.
    pub fn check(self) -> Result<CheckedAnswer<'a>, AnswerError> {
        match self {
            Self::Cli { head, body } => {
                check_secrets(head.iter().map(|&word| (Field::AnswerHead, word)))?;
                check_secrets([(Field::Answer, body)])?;
            }
            Self::Relay(text) => check_secrets([(Field::Answer, text)])?,
        }
        Ok(CheckedAnswer(self))
    }
}

/// What follows the first word on the first line, without the flags.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rest {
    Nothing,
    Scores,
    Words,
    ScoresAndWords,
}

/// The one word of an answer that is a pass. Small models write it in these forms too.
pub fn is_pass(word: &str) -> bool {
    ["pass", "pass.", "**pass**"]
        .iter()
        .any(|form| word.eq_ignore_ascii_case(form))
}

/// A seat that writes this begins a pass. It is a pass only if nothing else is there.
pub fn starts_pass(word: &str) -> bool {
    word.trim_matches(|sign: char| !sign.is_ascii_alphanumeric())
        .eq_ignore_ascii_case("pass")
}

impl<'a> CheckedAnswer<'a> {
    /// The first word and the form of the rest of its line. A list of scores can have no first word.
    /// The step compares them with its own form before the parser reads the parts.
    pub fn opening(&self) -> (&'a str, Rest) {
        match self.0 {
            AnswerInput::Cli { head, .. } => opening(head.iter().copied()),
            AnswerInput::Relay(source) => opening(first_line(source).0.split_ascii_whitespace()),
        }
    }

    /// Read texts of which the first one stands on the line of the first word.
    /// The command line loses the borders of the words, so only a relay answer can have this form.
    pub fn parse_same_line(self) -> Result<Answer<'a>, AnswerError> {
        let AnswerInput::Relay(source) = self.0 else {
            return Err(Fault::SameLine.into());
        };
        if source.len() > MAX_BYTES {
            return Err(AnswerError::TooBig);
        }
        let mut sections = parts(source);
        let line = sections.next().unwrap_or_default().trim();
        let (kind, text) = line
            .split_once(|c: char| c.is_ascii_whitespace())
            .ok_or(Fault::NoText)?;
        let mut words = text.split_ascii_whitespace();
        if words.next().is_some_and(starts_pass) {
            return Err(Fault::Pass.into());
        }
        // One word can be a title or a "none". A second line can be the real text.
        if words.next().is_none()
            || text.contains('\n')
            || text
                .split_ascii_whitespace()
                .any(|word| word.starts_with("--"))
        {
            return Err(Fault::SameLine.into());
        }
        let first = Part {
            to: None,
            because: Vec::new(),
            text: read_body(text.trim_start())?,
        };
        more_texts(kind, first, sections, false)
    }

    pub fn parse(self) -> Result<Answer<'a>, AnswerError> {
        match self.0 {
            AnswerInput::Cli { head, body } => {
                let mut left = MAX_BYTES
                    .checked_sub(body.len())
                    .ok_or(AnswerError::TooBig)?;
                for arg in head {
                    left = left
                        .checked_sub(arg.len().saturating_add(1))
                        .ok_or(AnswerError::TooBig)?;
                }
                parse_answer(head.iter().copied(), body, true)
            }
            AnswerInput::Relay(source) => {
                if source.len() > MAX_BYTES {
                    return Err(AnswerError::TooBig);
                }
                let (head, body) = first_line(source);
                parse_answer(head.split_ascii_whitespace(), body, false)
            }
        }
    }
}

fn opening<'a>(tokens: impl Iterator<Item = &'a str>) -> (&'a str, Rest) {
    let mut tokens = tokens.peekable();
    let word = tokens
        .next_if(|word| !starts_score(word))
        .unwrap_or_default();
    let mut rest = Rest::Nothing;
    while let Some(token) = tokens.next() {
        if token.starts_with("--") {
            let value = flag_value(token, &mut tokens);
            // This list is not whole. The parser names its flag.
            if value.ends_with(',') {
                break;
            }
        } else if token.contains('=') {
            rest = Rest::Scores;
        } else if starts_score(token) {
            tokens.next_if(|number| !number.starts_with("--"));
            rest = Rest::Scores;
        } else if rest == Rest::Scores {
            return (word, Rest::ScoresAndWords);
        } else {
            return (word, Rest::Words);
        }
    }
    (word, rest)
}

/// `A=8`, or the `A:` of `A: 8`.
fn starts_score(word: &str) -> bool {
    word.split_once('=')
        .map_or_else(|| word.strip_suffix(':'), |(letter, _)| Some(letter))
        .is_some_and(|letter| OptionId::parse(letter).is_some())
}

/// Whether a line can be an answer of its own: a list of scores or a pass.
fn is_ballot(line: &str) -> bool {
    match opening(line.split_ascii_whitespace()) {
        (_, Rest::Scores) => true,
        (word, Rest::Nothing) => starts_pass(word),
        _ => false,
    }
}

/// Read the value of a flag. A list can have spaces around its commas.
fn flag_value<'a>(flag: &str, tokens: &mut Peekable<impl Iterator<Item = &'a str>>) -> String {
    let mut value = tokens.next().unwrap_or_default().to_owned();
    if matches!(flag, "--because" | "--same") {
        while let Some(more) = tokens.next_if(|next| goes_on(&value, next)) {
            value.push_str(more);
        }
    }
    value
}

/// Whether the next word belongs to this list of facts.
pub fn goes_on(list: &str, next: &str) -> bool {
    !next.starts_with("--") && (list.ends_with(',') || next.starts_with(','))
}

#[derive(Default)]
struct Head<'a> {
    to: Option<Target>,
    because: Vec<EntryNo>,
    same: Vec<Join>,
    words: Vec<&'a str>,
}

fn read_head<'a>(tokens: impl Iterator<Item = &'a str>) -> Result<Head<'a>, AnswerError> {
    let mut tokens = tokens.peekable();
    let mut head = Head::default();
    while let Some(token) = tokens.next() {
        if template_token(token) {
            return Err(AnswerError::Template);
        }
        if token.starts_with("--") {
            set_flag(&mut head, token, &flag_value(token, &mut tokens))?;
        } else {
            head.words.push(token);
        }
    }
    Ok(head)
}

fn set_flag(head: &mut Head<'_>, flag: &str, value: &str) -> Result<(), AnswerError> {
    if value.split(',').any(template_token) {
        return Err(AnswerError::Template);
    }
    match flag {
        "--to" if head.to.is_none() => {
            let target = if value.starts_with('e') {
                entry_no(value).map(Target::Entry)
            } else {
                OptionId::parse(value).map(Target::Option)
            };
            head.to = Some(target.ok_or(Fault::To)?);
        }
        "--because" if head.because.is_empty() => {
            let mut seen = BTreeSet::new();

            for id in value.split(',') {
                let id = entry_no(id).ok_or(Fault::Because)?;
                if !seen.insert(id) {
                    return Err(Fault::Because.into());
                }
                head.because.push(id);
            }
        }
        "--same" if head.same.is_empty() => head.same = same_groups(value).ok_or(Fault::Same)?,
        _ => return Err(Fault::Flag.into()),
    }
    Ok(())
}

/// `A=C,B=D`: each group has two letters or more, and no letter stands two times.
fn same_groups(value: &str) -> Option<Vec<Join>> {
    let mut groups: Vec<_> = value.split(',').map(Join::parse).collect::<Option<_>>()?;
    let mut seen = BTreeSet::new();
    let mut letters = groups.iter().flat_map(Join::options);
    if !letters.all(|&letter| seen.insert(letter)) {
        return None;
    }
    groups.sort_unstable_by(|a, b| a.options().cmp(b.options()));
    Some(groups)
}

fn entry_no(value: &str) -> Option<EntryNo> {
    let digits = value.strip_prefix('e')?;
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok().and_then(EntryNo::new)
}

fn parse_answer<'a>(
    tokens: impl Iterator<Item = &'a str>,
    body: &'a str,
    cli: bool,
) -> Result<Answer<'a>, AnswerError> {
    let mut tokens = tokens.peekable();
    if tokens.peek().is_some_and(|word| starts_score(word)) {
        // The hall does not choose between two votes, or between a vote and a pass.
        if body.lines().any(is_ballot) {
            return Err(Fault::Word.into());
        }
        let head = read_head(tokens)?;
        return if head.to.is_none() {
            parse_ballot("", head, body)
        } else {
            Err(Fault::To.into())
        };
    }
    let kind = tokens.next().ok_or(Fault::Word)?;
    if is_pass(kind) {
        return if tokens.next().is_none() && body.trim().is_empty() {
            Ok(Answer::Pass)
        } else {
            Err(Fault::Pass.into())
        };
    }
    let mut chars = kind.bytes();
    if !chars.next().is_some_and(|b| b.is_ascii_lowercase())
        || !chars.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        return Err(Fault::Word.into());
    }
    let head = read_head(tokens)?;
    if head.words.is_empty() {
        parse_texts(kind, head, body, cli)
    } else if head.to.is_none() {
        parse_ballot(kind, head, body)
    } else {
        Err(Fault::To.into())
    }
}

fn parse_ballot<'a>(
    kind: &'a str,
    head: Head<'a>,
    body: &'a str,
) -> Result<Answer<'a>, AnswerError> {
    if body.lines().any(|line| line == "---") {
        return Err(Fault::Separator.into());
    }
    let body = strip_eol(body);
    let because = head.because;
    if !head
        .words
        .iter()
        .any(|word| word.contains('=') || starts_score(word))
    {
        if !head.same.is_empty() {
            return Err(Fault::NoSame.into());
        }
        return parse_choice(kind, &head.words, because, body);
    }
    Ok(Answer::Score {
        kind,
        scores: read_scores(&head.words).ok_or(Fault::Numbers)?,
        because,
        same: head.same,
        reason: read_reason(body)?,
    })
}

/// Read `A=8 B=3` or `A: 8 B: 3`. One comma can stand between two scores.
fn read_scores(words: &[&str]) -> Option<BTreeMap<OptionId, i16>> {
    let mut words = words.iter().peekable();
    let mut scores = BTreeMap::new();
    while let Some(word) = words.next() {
        let (letter, mut score) = match word.split_once('=') {
            Some(score) => score,
            None => (word.strip_suffix(':')?, *words.next()?),
        };
        if words.peek().is_some() {
            score = score.strip_suffix(',').unwrap_or(score);
        }
        let last = scores.insert(OptionId::parse(letter)?, score.parse().ok()?);
        if last.is_some() {
            return None;
        }
    }
    Some(scores)
}

/// A ballot with one word: a number, an option or `none`.
fn parse_choice<'a>(
    kind: &'a str,
    words: &[&str],
    because: Vec<EntryNo>,
    body: &'a str,
) -> Result<Answer<'a>, AnswerError> {
    let (word, value) = match *words {
        [word] => (word, number(word)),
        [word, next, ..]
            if number(word).is_some() && !next.starts_with(|c: char| c.is_ascii_digit()) =>
        {
            return Err(Fault::SameLine.into());
        }
        _ => return Err(Fault::Number.into()),
    };
    if let Some(value) = value {
        return Ok(Answer::Number {
            kind,
            value,
            because,
            reason: read_reason(body)?,
        });
    }
    // Only a number can stand alone here. A choice needs a reason.
    if body.is_empty() {
        return Err(Fault::Number.into());
    }
    let option = if word == "none" {
        None
    } else {
        Some(OptionId::parse(word).ok_or(Fault::Number)?)
    };
    Ok(Answer::Pick {
        kind,
        option,
        because,
        reason: read_body(body)?,
    })
}

/// Only digits. The hall does not guess what a comma, a point or a unit means.
fn number(word: &str) -> Option<u64> {
    if !word.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    word.parse().ok().filter(|&value| value <= MOST_NUMBER)
}

/// The reason of a ballot. It can be empty.
fn read_reason(body: &str) -> Result<Text<'_>, AnswerError> {
    if body.is_empty() {
        Ok(Text(""))
    } else {
        read_body(body)
    }
}

fn parse_texts<'a>(
    kind: &'a str,
    head: Head<'a>,
    body: &'a str,
    cli: bool,
) -> Result<Answer<'a>, AnswerError> {
    if !head.same.is_empty() {
        return Err(Fault::NoSame.into());
    }
    let mut sections = parts(body);
    let first = sections.next().ok_or(Fault::NoText)?;
    let first = if cli && head.to.is_none() && head.because.is_empty() && has_head(kind, first) {
        text_part(kind, first)?
    } else {
        Part {
            to: head.to,
            because: head.because,
            text: read_body(first)?,
        }
    };
    more_texts(kind, first, sections, cli)
}

/// Read each text after a line `---`.
fn more_texts<'a>(
    kind: &'a str,
    first: Part<'a>,
    sections: impl Iterator<Item = &'a str>,
    cli: bool,
) -> Result<Answer<'a>, AnswerError> {
    let targeted = first.to.is_some();
    let mut out = vec![first];
    for section in sections {
        if section.trim().is_empty() {
            return Err(Fault::Separator.into());
        }
        let part = if targeted || has_head(kind, section) {
            text_part(kind, section)?
        } else {
            let (line, rest) = first_line(section);
            // A small model writes the first word again above each text.
            let is_repeat = !cli && line.trim() == kind;
            Part {
                to: None,
                because: Vec::new(),
                text: read_body(if is_repeat { rest } else { section })?,
            }
        };
        if part.to.is_some() != targeted {
            return Err(Fault::To.into());
        }
        out.push(part);
    }
    Ok(Answer::Texts { kind, parts: out })
}

/// Read a text that has its own first line.
fn text_part<'a>(kind: &str, section: &'a str) -> Result<Part<'a>, AnswerError> {
    let (line, body) = first_line(section);
    let mut tokens = line.split_ascii_whitespace();
    if tokens.next() != Some(kind) {
        return Err(Fault::Head.into());
    }
    let head = read_head(tokens)?;
    if !head.words.is_empty() {
        return Err(Fault::SameLine.into());
    }
    if !head.same.is_empty() {
        return Err(Fault::NoSame.into());
    }
    Ok(Part {
        to: head.to,
        because: head.because,
        text: read_body(body)?,
    })
}

fn has_head(kind: &str, body: &str) -> bool {
    let mut tokens = first_line(body).0.split_ascii_whitespace();
    tokens.next() == Some(kind) && tokens.next().is_some_and(|word| word.starts_with("--"))
}

fn first_line(text: &str) -> (&str, &str) {
    text.split_once('\n').map_or((text, ""), |(head, body)| {
        (head.trim_end_matches('\r'), body)
    })
}

fn parts(body: &str) -> impl Iterator<Item = &str> {
    let mut rest = Some(body);
    std::iter::from_fn(move || {
        let body = rest.take()?;
        let mut offset = 0;
        for line in body.split_inclusive('\n') {
            if strip_eol(line) == "---" {
                rest = Some(&body[offset + line.len()..]);
                return Some(strip_eol(&body[..offset]));
            }
            offset += line.len();
        }
        Some(strip_eol(body))
    })
}

fn strip_eol(text: &str) -> &str {
    text.strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(text)
}

fn template_token(word: &str) -> bool {
    matches!(word, "ID" | "NUMBER")
        || word
            .rsplit_once('=')
            .is_some_and(|(_, value)| value == "NUMBER")
}

fn read_body(body: &str) -> Result<Text<'_>, AnswerError> {
    for line in body.lines() {
        let line = line.trim();
        let (start, rest) = line
            .split_once(',')
            .map_or((line, None), |(start, rest)| (start, Some(rest)));
        if (start.eq_ignore_ascii_case("your text") || start.eq_ignore_ascii_case("your reason"))
            && rest.is_none_or(|rest| {
                rest.trim_start().starts_with("at most ") && rest.ends_with(" characters")
            })
        {
            return Err(AnswerError::Template);
        }
    }
    Text::from_checked(body)
}

/// The wrong part of an answer. It holds no text of the answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fault {
    Word,
    Pass,
    SameLine,
    Flag,
    To,
    Because,
    ManyFacts(u16),
    Numbers,
    Same,
    NoSame,
    Number,
    Separator,
    NoText,
    ManyTexts(usize),
    Head,
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Word => "The answer does not start with the right word. Write nothing before it.",
            Self::Pass => "A pass has no other text. To pass, write only: pass",
            Self::SameLine => "Other text is on the first line. Write your text on the next line.",
            Self::Flag => "A flag is not valid, or it comes two times.",
            Self::To => "The part --to is missing or not valid.",
            Self::Because => {
                "The part --because is not valid. Leave it out, or give only ids that your card permits there, with a comma between them."
            }
            Self::ManyFacts(most) => {
                return write!(f, "The part --because has too many ids. Name at most {most}.");
            }
            Self::Numbers => {
                "The numbers are not valid. Give each letter on your card one number."
            }
            Self::Same => {
                "The part --same is not valid. Give two or more letters from your card with = between them, each letter one time, such as --same A=B or --same A=B,C=D."
            }
            Self::NoSame => "The part --same is not valid here. Leave it out.",
            Self::Number => {
                "The number is not valid. Write one whole number with only digits, with no comma, point or unit."
            }
            Self::Separator => "A line --- is not valid here.",
            Self::NoText => "There is no text.",
            Self::ManyTexts(most) => {
                return write!(
                    f,
                    "There are too many texts. A line --- starts a new text. Send at most {most}."
                );
            }
            Self::Head => "Each text after a line --- needs its own first line.",
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AnswerError {
    Secret(SecretRefusal),
    Template,
    Form(Fault),
    TooManyLines,
    /// The size counts the escaped form, because the hall shows that form.
    TooLong {
        size: usize,
        max: usize,
    },
    TooBig,
}

impl From<Fault> for AnswerError {
    fn from(value: Fault) -> Self {
        Self::Form(value)
    }
}

impl From<SecretRefusal> for AnswerError {
    fn from(value: SecretRefusal) -> Self {
        Self::Secret(value)
    }
}

impl fmt::Display for AnswerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Secret(refusal) => refusal.fmt(f),
            Self::Template => f.write_str("Replace the template words. Send the answer again."),
            Self::Form(fault) => fault.fmt(f),
            Self::TooManyLines => {
                f.write_str("Use at most 8 lines for each text. Send the answer again.")
            }
            Self::TooLong { size, max } => write!(
                f,
                "This text counts as {size} characters. The limit is {max}. Shorten it and send it again."
            ),
            Self::TooBig => {
                f.write_str("This answer is much too long. Shorten it and send it again.")
            }
        }
    }
}

impl std::error::Error for AnswerError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Field {
    Format,
    Question,
    Option(usize),
    Order,
    Reason,
    Answer,
    AnswerHead,
    Family,
}

impl fmt::Display for Field {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Format => f.write_str("format name"),
            Self::Question => f.write_str("question"),
            Self::Option(n) => write!(f, "option {n}"),
            Self::Order => f.write_str("order"),
            Self::Reason => f.write_str("reason"),
            Self::Answer => f.write_str("answer"),
            Self::AnswerHead => f.write_str("answer head"),
            Self::Family => f.write_str("family"),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FormOfSecret {
    PrivateKey,
    GitHub,
    Aws,
    ApiKey,
    Slack,
}

impl fmt::Display for FormOfSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::PrivateKey => "private key",
            Self::GitHub => "GitHub token",
            Self::Aws => "AWS access key",
            Self::ApiKey => "API key",
            Self::Slack => "Slack token",
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SecretRefusal {
    pub field: Field,
    pub form: FormOfSecret,
}

impl fmt::Display for SecretRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Not saved: {} looks like a {}. Remove the key and send the request again.",
            self.field, self.form
        )
    }
}

impl std::error::Error for SecretRefusal {}

pub fn check_secrets<'a>(
    fields: impl IntoIterator<Item = (Field, &'a str)>,
) -> Result<(), SecretRefusal> {
    for (field, text) in fields {
        if let Some(form) = secret_form(text) {
            return Err(SecretRefusal { field, form });
        }
    }
    Ok(())
}

fn secret_form(text: &str) -> Option<FormOfSecret> {
    for (_, tail) in text
        .match_indices("-----BEGIN ")
        .map(|(i, matched)| (i, &text[i + matched.len()..]))
    {
        if [
            "PRIVATE KEY-----",
            "OPENSSH PRIVATE KEY-----",
            "RSA PRIVATE KEY-----",
            "EC PRIVATE KEY-----",
            "DSA PRIVATE KEY-----",
            "ENCRYPTED PRIVATE KEY-----",
            "PGP PRIVATE KEY BLOCK-----",
        ]
        .iter()
        .any(|head| tail.starts_with(head))
        {
            return Some(FormOfSecret::PrivateKey);
        }
    }
    let mut at_boundary = true;
    for (i, sign) in text.char_indices() {
        if at_boundary && sign.is_ascii_alphabetic() {
            for &(prefix, form, signs, length) in TOKEN_FORMS {
                if text[i..]
                    .strip_prefix(prefix)
                    .is_some_and(|tail| length.matches(tail, signs))
                {
                    return Some(form);
                }
            }
        }
        at_boundary = !sign.is_ascii_alphanumeric();
    }
    None
}

#[derive(Clone, Copy)]
enum TokenSigns {
    UpperOrDigit,
    Alphanumeric,
    Word,
}

impl TokenSigns {
    fn allows(self, byte: u8) -> bool {
        match self {
            Self::UpperOrDigit => byte.is_ascii_uppercase() || byte.is_ascii_digit(),
            Self::Alphanumeric => byte.is_ascii_alphanumeric(),
            Self::Word => byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'),
        }
    }
}

#[derive(Clone, Copy)]
enum TokenLength {
    Exact(usize),
    AtLeast(usize),
}

impl TokenLength {
    fn matches(self, tail: &str, signs: TokenSigns) -> bool {
        let size = match self {
            Self::Exact(size) | Self::AtLeast(size) => size,
        };
        let bytes = tail.as_bytes();
        let Some(body) = bytes.get(..size) else {
            return false;
        };
        // A dash or underscore can mark the end of a fixed-length value.
        body.iter().all(|&byte| signs.allows(byte))
            && (matches!(self, Self::AtLeast(_))
                || bytes
                    .get(size)
                    .is_none_or(|&byte| !signs.allows(byte) || matches!(byte, b'_' | b'-')))
    }
}

use FormOfSecret::{ApiKey, Aws, GitHub, Slack};
use TokenLength::{AtLeast, Exact};
use TokenSigns::{Alphanumeric, UpperOrDigit, Word};

const TOKEN_FORMS: &[(&str, FormOfSecret, TokenSigns, TokenLength)] = &[
    ("AKIA", Aws, UpperOrDigit, Exact(16)),
    ("ASIA", Aws, UpperOrDigit, Exact(16)),
    ("ghp_", GitHub, Alphanumeric, AtLeast(36)),
    ("gho_", GitHub, Alphanumeric, AtLeast(36)),
    ("ghu_", GitHub, Alphanumeric, AtLeast(36)),
    ("ghs_", GitHub, Alphanumeric, AtLeast(36)),
    ("ghr_", GitHub, Alphanumeric, AtLeast(36)),
    ("github_pat_", GitHub, Word, AtLeast(82)),
    ("sk-", ApiKey, Word, AtLeast(20)),
    ("xoxb-", Slack, Word, AtLeast(20)),
    ("xoxp-", Slack, Word, AtLeast(20)),
    ("xoxa-", Slack, Word, AtLeast(20)),
    ("xoxr-", Slack, Word, AtLeast(20)),
    ("xoxs-", Slack, Word, AtLeast(20)),
    ("AIza", ApiKey, Word, Exact(35)),
    ("glpat-", ApiKey, Word, Exact(20)),
    ("npm_", ApiKey, Alphanumeric, Exact(36)),
];
