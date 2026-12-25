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
