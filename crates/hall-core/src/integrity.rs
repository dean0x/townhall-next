//! Fixed domains and framing for store sums and access words.

use crate::entry::{SeatId, TalkId};

fn add(hash: &mut blake3::Hasher, field: &[u8]) {
    hash.update(&(field.len() as u64).to_le_bytes());
    hash.update(field);
}

fn sum(domain: &[u8], fields: &[&[u8]]) -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    add(&mut hash, domain);
    for field in fields {
        add(&mut hash, field);
    }
    *hash.finalize().as_bytes()
}

pub fn body_sum(salt: &[u8; 32], text: &str) -> [u8; 32] {
    sum(b"hall body 1", &[salt, text.as_bytes()])
}

pub fn format_sum(bytes: &[u8]) -> [u8; 32] {
    sum(b"hall format 1", &[bytes])
}

pub fn request_sum(bytes: &[u8]) -> [u8; 32] {
    sum(b"hall request 1", &[bytes])
}

pub fn talk_sum(id: &TalkId, format: &[u8; 32], rules: u32, key: &[u8; 32]) -> [u8; 32] {
    sum(
        b"hall talk 1",
        &[id.as_str().as_bytes(), format, &rules.to_le_bytes(), key],
    )
}

pub fn row_sum(previous: &[u8; 32], numbers: &[i64], fields: &[&[u8]]) -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    add(&mut hash, b"hall row 1");
    hash.update(previous);
    hash.update(&(numbers.len() as u64).to_le_bytes());
    for &number in numbers {
        hash.update(&number.to_le_bytes());
    }
    for field in fields {
        add(&mut hash, field);
    }
    *hash.finalize().as_bytes()
}

pub const TAG_ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

pub fn tag(bytes: &[u8; 32]) -> String {
    let number = bytes[..5]
        .iter()
        .fold(0u64, |n, &b| (n << 8) | u64::from(b));
    (0..8)
        .rev()
        .map(|i| char::from(TAG_ALPHABET[((number >> (i * 5)) & 31) as usize]))
        .collect()
}

pub fn word(id: &TalkId, seat: Option<SeatId>, key: &[u8; 32]) -> String {
    let name = seat.map_or_else(|| "lead".into(), |seat| seat.to_string());
    let mut hash = blake3::Hasher::new_keyed(key);
    add(&mut hash, b"hall word 1");
    add(&mut hash, id.as_str().as_bytes());
    add(&mut hash, name.as_bytes());
    format!("{}-{name}-{}", id.as_str(), tag(hash.finalize().as_bytes()))
}

/// The form of a word or of an act code. The form alone does not prove that it is real.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Form {
    Word(Option<SeatId>),
    Act,
}

/// Find each form in a text of small letters, with the text that starts at it.
pub fn forms(text: &str) -> impl Iterator<Item = (TalkId, Form, &str)> {
    text.match_indices('t').filter_map(|(start, _)| {
        let rest = &text[start..];
        let mut parts = rest[..rest.floor_char_boundary(160)].splitn(5, '-');
        let id = TalkId::parse(parts.next()?)?;
        let role = parts.next()?;
        let seat = if role == "lead" {
            None
        } else {
            Some(SeatId::new(role.strip_prefix('s')?.parse().ok()?)?)
        };
        let part = parts.next()?;
        if starts_with_tag(part) {
            return Some((id, Form::Word(seat), rest));
        }
        (seat.is_some()
            && is_pair(part)
            && parts.next()?.strip_prefix('o').is_some_and(is_pair)
            && starts_with_tag(parts.next()?))
        .then_some((id, Form::Act, rest))
    })
}

fn starts_with_tag(part: &str) -> bool {
    part.as_bytes()
        .get(..8)
        .is_some_and(|tag| tag.iter().all(|byte| TAG_ALPHABET.contains(byte)))
}

fn is_pair(part: &str) -> bool {
    part.split_once('.').is_some_and(|(a, b)| {
        [a, b]
            .into_iter()
            .all(|n| !n.is_empty() && n.bytes().all(|byte| byte.is_ascii_digit()))
    })
}
