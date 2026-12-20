//! Parsers for the two achievement messages the game sends at character login.
//! The layouts are described in `docs/protocol.md`.
//!
//! Both parsers are strict: a message only counts as a match if *every* record is well-formed and
//! the record sizes add up to the message length. That is what lets [`crate::detect`] find the
//! messages by shape alone, without knowing the packet type numbers, which change every patch.

use crate::datetime::GameDateTime;
use serde::Serialize;
use thiserror::Error;

/// Size of one completed-step record.
pub const COMPLETED_RECORD_LEN: usize = 14;
/// The game sends completed steps in chunks of at most this many records.
pub const COMPLETED_CHUNK_MAX: usize = 1000;
/// Highest step number accepted. Real achievements go up to 6; leave headroom.
pub const MAX_STEP: u8 = 10;
/// Most counters seen on one progress entry is 6 (multi-requirement steps); leave headroom.
pub const MAX_PROGRESS_VALUES: usize = 16;
/// Unknown bytes allowed after the last record (observed: 1 for completed chunks, 3 for progress).
pub const MAX_TRAILER: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CompletedStep {
    pub achievement_id: u32,
    pub step: u8,
    pub completed_at: GameDateTime,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProgressEntry {
    pub achievement_id: u32,
    /// The step these counters count towards (always a step that is not completed yet).
    pub step: u8,
    /// One counter per requirement of the step, in codex order.
    pub values: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProgressList {
    /// Same in every entry; probably the roster id (unconfirmed).
    pub owner: u64,
    pub entries: Vec<ProgressEntry>,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ParseError {
    #[error("message too short")]
    TooShort,
    #[error("record count is zero")]
    Empty,
    #[error("record count {0} exceeds the chunk maximum")]
    TooMany(usize),
    #[error("length does not match the record count")]
    LengthMismatch,
    #[error("record {index} is malformed: {reason}")]
    BadRecord { index: usize, reason: &'static str },
    #[error("entries disagree about the owner id")]
    MixedOwner,
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// Parses a completed-steps chunk. `body` starts at the `u16` record count.
///
/// ```text
/// u16 count
/// count × [ u32 achievement_id | u8 1 | u8 step | 6-byte date | 2 bytes 0 ]
/// up to MAX_TRAILER unknown bytes
/// ```
pub fn parse_completed_chunk(body: &[u8]) -> Result<Vec<CompletedStep>, ParseError> {
    let count = usize::from(u16_at(body, 0).ok_or(ParseError::TooShort)?);
    if count == 0 {
        return Err(ParseError::Empty);
    }
    if count > COMPLETED_CHUNK_MAX {
        return Err(ParseError::TooMany(count));
    }
    let records_end = 2 + count * COMPLETED_RECORD_LEN;
    if body.len() < records_end || body.len() - records_end > MAX_TRAILER {
        return Err(ParseError::LengthMismatch);
    }

    let mut out = Vec::with_capacity(count);
    let (records, rest) = body[2..records_end].as_chunks::<COMPLETED_RECORD_LEN>();
    debug_assert!(rest.is_empty());
    for (index, r) in records.iter().enumerate() {
        let bad = |reason| ParseError::BadRecord { index, reason };
        let achievement_id = u32::from_le_bytes([r[0], r[1], r[2], r[3]]);
        if achievement_id == 0 {
            return Err(bad("zero achievement id"));
        }
        if r[4] != 1 {
            return Err(bad("marker byte is not 1"));
        }
        let step = r[5];
        if step == 0 || step > MAX_STEP {
            return Err(bad("step out of range"));
        }
        if r[12] != 0 || r[13] != 0 {
            return Err(bad("padding is not zero"));
        }
        let completed_at = GameDateTime::decode(&r[6..12]).ok_or(bad("invalid date"))?;
        out.push(CompletedStep {
            achievement_id,
            step,
            completed_at,
        });
    }
    Ok(out)
}

/// Parses the progress message. `body` starts at the `u16` entry count.
///
/// ```text
/// u16 count
/// count × [ u32 achievement_id | u64 owner | u16 n | n × u32 values | u8 step ]
/// up to MAX_TRAILER unknown bytes
/// ```
pub fn parse_progress(body: &[u8]) -> Result<ProgressList, ParseError> {
    let count = usize::from(u16_at(body, 0).ok_or(ParseError::TooShort)?);
    if count == 0 {
        return Err(ParseError::Empty);
    }
    // Smallest possible entry is 4 + 8 + 2 + 4 + 1 = 19 bytes: reject impossible counts early.
    if body.len() < 2 + count * 19 {
        return Err(ParseError::LengthMismatch);
    }

    let mut at = 2;
    let mut owner = None;
    let mut entries = Vec::with_capacity(count);
    for index in 0..count {
        let bad = |reason| ParseError::BadRecord { index, reason };
        let achievement_id = u32_at(body, at).ok_or(ParseError::LengthMismatch)?;
        let this_owner = u64_at(body, at + 4).ok_or(ParseError::LengthMismatch)?;
        let n = usize::from(u16_at(body, at + 12).ok_or(ParseError::LengthMismatch)?);
        at += 14;
        if achievement_id == 0 {
            return Err(bad("zero achievement id"));
        }
        if n == 0 || n > MAX_PROGRESS_VALUES {
            return Err(bad("value count out of range"));
        }
        let mut values = Vec::with_capacity(n);
        for _ in 0..n {
            values.push(u32_at(body, at).ok_or(ParseError::LengthMismatch)?);
            at += 4;
        }
        let step = *body.get(at).ok_or(ParseError::LengthMismatch)?;
        at += 1;
        if step == 0 || step > MAX_STEP {
            return Err(bad("step out of range"));
        }
        match owner {
            None => owner = Some(this_owner),
            Some(o) if o != this_owner => return Err(ParseError::MixedOwner),
            Some(_) => {}
        }
        entries.push(ProgressEntry {
            achievement_id,
            step,
            values,
        });
    }
    if body.len() - at > MAX_TRAILER {
        return Err(ParseError::LengthMismatch);
    }
    Ok(ProgressList {
        owner: owner.expect("count > 0"),
        entries,
    })
}

/// Builders for synthetic messages, used by this crate's tests and available to others with the
/// `replay` feature. Never used to send anything.
#[cfg(any(test, feature = "replay"))]
pub mod build {
    use super::*;

    pub fn completed_chunk(steps: &[CompletedStep], trailer: &[u8]) -> Vec<u8> {
        let mut b = Vec::with_capacity(2 + steps.len() * COMPLETED_RECORD_LEN + trailer.len());
        b.extend_from_slice(&(steps.len() as u16).to_le_bytes());
        for s in steps {
            b.extend_from_slice(&s.achievement_id.to_le_bytes());
            b.push(1);
            b.push(s.step);
            b.extend_from_slice(&s.completed_at.encode());
            b.extend_from_slice(&[0, 0]);
        }
        b.extend_from_slice(trailer);
        b
    }

    pub fn progress(list: &ProgressList, trailer: &[u8]) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(&(list.entries.len() as u16).to_le_bytes());
        for e in &list.entries {
            b.extend_from_slice(&e.achievement_id.to_le_bytes());
            b.extend_from_slice(&list.owner.to_le_bytes());
            b.extend_from_slice(&(e.values.len() as u16).to_le_bytes());
            for v in &e.values {
                b.extend_from_slice(&v.to_le_bytes());
            }
            b.push(e.step);
        }
        b.extend_from_slice(trailer);
        b
    }
}

#[cfg(test)]
mod tests {
    use super::build::*;
    use super::*;

    pub(crate) fn date() -> GameDateTime {
        GameDateTime {
            year: 2025,
            month: 7,
            day: 6,
            hour: 17,
            minute: 53,
            second: 25,
            millisecond: 120,
        }
    }

    fn steps() -> Vec<CompletedStep> {
        vec![
            CompletedStep {
                achievement_id: 6130335,
                step: 1,
                completed_at: date(),
            },
            CompletedStep {
                achievement_id: 6130335,
                step: 2,
                completed_at: date(),
            },
            CompletedStep {
                achievement_id: 3010000,
                step: 4,
                completed_at: date(),
            },
        ]
    }

    fn progress_list() -> ProgressList {
        ProgressList {
            owner: 4242,
            entries: vec![
                ProgressEntry {
                    achievement_id: 6130335,
                    step: 3,
                    values: vec![50],
                },
                ProgressEntry {
                    achievement_id: 4020125,
                    step: 1,
                    values: vec![100, 100, 100, 0, 100],
                },
            ],
        }
    }

    #[test]
    fn completed_round_trip_with_trailer() {
        let s = steps();
        for trailer in [&[][..], &[0x07], &[1, 2, 3, 4]] {
            assert_eq!(
                parse_completed_chunk(&completed_chunk(&s, trailer)).unwrap(),
                s
            );
        }
    }

    #[test]
    fn completed_rejects_wrong_length_and_bad_records() {
        let s = steps();
        assert_eq!(
            parse_completed_chunk(&completed_chunk(&s, &[0; 5])),
            Err(ParseError::LengthMismatch)
        );
        let mut b = completed_chunk(&s, &[]);
        b.truncate(b.len() - 1);
        assert_eq!(parse_completed_chunk(&b), Err(ParseError::LengthMismatch));

        let mut b = completed_chunk(&s, &[]);
        b[2 + 4] = 2; // marker byte of record 0
        assert!(matches!(
            parse_completed_chunk(&b),
            Err(ParseError::BadRecord { index: 0, .. })
        ));

        let mut b = completed_chunk(&s, &[]);
        b[2 + 14 + 5] = 0; // step of record 1
        assert!(matches!(
            parse_completed_chunk(&b),
            Err(ParseError::BadRecord { index: 1, .. })
        ));

        assert_eq!(parse_completed_chunk(&[0, 0]), Err(ParseError::Empty));
        assert_eq!(parse_completed_chunk(&[1]), Err(ParseError::TooShort));
    }

    #[test]
    fn progress_round_trip() {
        let p = progress_list();
        assert_eq!(parse_progress(&progress(&p, &[0, 0, 1])).unwrap(), p);
    }

    #[test]
    fn progress_rejects_mixed_owner_and_overrun() {
        let p = progress_list();
        let mut b = progress(&p, &[]);
        // owner of the second entry starts after entry 1 (2 + 4 + 8 + 2 + 4 + 1) plus its id.
        let second_owner = 2 + 19 + 4;
        b[second_owner] ^= 1;
        assert_eq!(parse_progress(&b), Err(ParseError::MixedOwner));

        let b = progress(&p, &[0; 5]);
        assert_eq!(parse_progress(&b), Err(ParseError::LengthMismatch));
        let mut b = progress(&p, &[]);
        b.pop();
        assert_eq!(parse_progress(&b), Err(ParseError::LengthMismatch));
    }
}
