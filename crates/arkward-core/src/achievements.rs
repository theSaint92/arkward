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
/// Achievement ids are 7 or 8 digits (1010000 to 80000028 seen). Anything outside is another
/// message that happens to fit the layout (seen: a 1-entry "progress" with id 2258698241).
pub const ACHIEVEMENT_IDS: std::ops::RangeInclusive<u32> = 1_000_000..=99_999_999;
/// Highest step number accepted. Real achievements go up to 6; leave headroom.
pub const MAX_STEP: u8 = 10;
/// Most counters seen on one progress entry is 6 (multi-requirement steps); leave headroom.
pub const MAX_PROGRESS_VALUES: usize = 16;
/// A field order not in the known lists only counts for a message with at least this many
/// records: short messages from other systems can fit some order by chance (seen: 1-record
/// messages of 40 bytes), a run of this many well-formed records can't.
pub const MIN_RECORDS_UNKNOWN_ORDER: usize = 16;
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

/// The fields of a completed-step record. Their order changes with game patches, so the parser
/// tries every order (see [`COMPLETED_ORDERS`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletedField {
    /// `u32`, never 0.
    Id,
    /// `u8`, always 1.
    Marker,
    /// `u8`, 1..=MAX_STEP.
    Step,
    /// 6-byte date followed by 2 zero bytes.
    Date,
}

fn completed_field_len(f: CompletedField) -> usize {
    match f {
        CompletedField::Id => 4,
        CompletedField::Marker | CompletedField::Step => 1,
        CompletedField::Date => 8,
    }
}

/// Orders seen so far, newest first. Any other order is tried after these.
pub const COMPLETED_KNOWN: [[CompletedField; 4]; 2] = {
    use CompletedField::*;
    [
        // Client 20261216_353.
        [Id, Date, Step, Marker],
        // Client 20261211_350 and earlier.
        [Id, Marker, Step, Date],
    ]
};

/// The fields of a progress entry; their order changes with patches like [`CompletedField`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressField {
    /// `u32`, never 0.
    Id,
    /// `u64`, the same in every entry.
    Owner,
    /// `u16 n` then `n × u32`, 1 <= n <= MAX_PROGRESS_VALUES.
    Values,
    /// `u8`, 1..=MAX_STEP.
    Step,
}

/// Orders seen so far, newest first. Any other order is tried after these.
pub const PROGRESS_KNOWN: [[ProgressField; 4]; 2] = {
    use ProgressField::*;
    [
        // Client 20261216_353.
        [Step, Id, Values, Owner],
        // Client 20261211_350 and earlier.
        [Id, Owner, Values, Step],
    ]
};

/// All 24 orders of four fields, the known ones first.
fn orders<T: Copy + PartialEq>(known: &[[T; 4]], fields: [T; 4]) -> Vec<[T; 4]> {
    let mut out: Vec<[T; 4]> = known.to_vec();
    for i in 0..4 * 4 * 4 * 4 {
        let idx = [i / 64, i / 16 % 4, i / 4 % 4, i % 4];
        let distinct = (0..4).all(|x| (x + 1..4).all(|y| idx[x] != idx[y]));
        let order = idx.map(|k| fields[k]);
        if distinct && !out.contains(&order) {
            out.push(order);
        }
    }
    out
}

/// Every field order the completed-steps parser tries, in the order it tries them.
pub fn completed_orders() -> Vec<[CompletedField; 4]> {
    use CompletedField::*;
    orders(&COMPLETED_KNOWN, [Id, Marker, Step, Date])
}

/// Every field order the progress parser tries, in the order it tries them.
pub fn progress_orders() -> Vec<[ProgressField; 4]> {
    use ProgressField::*;
    orders(&PROGRESS_KNOWN, [Id, Owner, Values, Step])
}

/// Parses a completed-steps chunk. `body` starts at the `u16` record count.
///
/// ```text
/// u16 count
/// count × 14-byte record: u32 id, u8 1, u8 step, 6-byte date + 2 bytes 0, in a patch-dependent order
/// up to MAX_TRAILER unknown bytes
/// ```
/// Tries the known field orders, then (for at least [`MIN_RECORDS_UNKNOWN_ORDER`] records) every
/// other order, and returns the first under which all records are valid. If none fits, the error
/// is the one from the newest known order.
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
    let records = &body[2..records_end];
    let mut first_err = None;
    let tries = if count >= MIN_RECORDS_UNKNOWN_ORDER {
        24
    } else {
        COMPLETED_KNOWN.len()
    };
    for order in completed_orders().into_iter().take(tries) {
        match parse_completed_records(records, count, order) {
            Ok(steps) => return Ok(steps),
            Err(e) => {
                first_err.get_or_insert(e);
            }
        }
    }
    Err(first_err.expect("at least one order"))
}

/// Parses `count` records laid out in `order`.
pub fn parse_completed_records(
    records: &[u8],
    count: usize,
    order: [CompletedField; 4],
) -> Result<Vec<CompletedStep>, ParseError> {
    let mut offset = [0usize; 4];
    let mut at = 0;
    for f in order {
        offset[f as usize] = at;
        at += completed_field_len(f);
    }
    let [id_at, marker_at, step_at, date_at] = offset;

    let mut out = Vec::with_capacity(count);
    let (chunks, _) = records.as_chunks::<COMPLETED_RECORD_LEN>();
    for (index, r) in chunks.iter().take(count).enumerate() {
        let bad = |reason| ParseError::BadRecord { index, reason };
        let achievement_id = u32::from_le_bytes(r[id_at..id_at + 4].try_into().unwrap());
        if !ACHIEVEMENT_IDS.contains(&achievement_id) {
            return Err(bad("achievement id out of range"));
        }
        if r[marker_at] != 1 {
            return Err(bad("marker byte is not 1"));
        }
        let step = r[step_at];
        if step == 0 || step > MAX_STEP {
            return Err(bad("step out of range"));
        }
        if r[date_at + 6] != 0 || r[date_at + 7] != 0 {
            return Err(bad("padding is not zero"));
        }
        let completed_at =
            GameDateTime::decode(&r[date_at..date_at + 6]).ok_or(bad("invalid date"))?;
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
/// count × entry: u32 id, u64 owner, (u16 n, n × u32 values), u8 step, in a patch-dependent order
/// up to MAX_TRAILER unknown bytes
/// ```
/// Tries every field order like [`parse_completed_chunk`].
pub fn parse_progress(body: &[u8]) -> Result<ProgressList, ParseError> {
    let count = usize::from(u16_at(body, 0).ok_or(ParseError::TooShort)?);
    if count == 0 {
        return Err(ParseError::Empty);
    }
    // Smallest possible entry is 4 + 8 + 2 + 4 + 1 = 19 bytes: reject impossible counts early.
    if body.len() < 2 + count * 19 {
        return Err(ParseError::LengthMismatch);
    }
    let mut first_err = None;
    let tries = if count >= MIN_RECORDS_UNKNOWN_ORDER {
        24
    } else {
        PROGRESS_KNOWN.len()
    };
    for order in progress_orders().into_iter().take(tries) {
        match parse_progress_in(body, count, order) {
            Ok(list) => return Ok(list),
            Err(e) => {
                first_err.get_or_insert(e);
            }
        }
    }
    Err(first_err.expect("at least one order"))
}

fn parse_progress_in(
    body: &[u8],
    count: usize,
    order: [ProgressField; 4],
) -> Result<ProgressList, ParseError> {
    let mut at = 2;
    let mut owner = None;
    let mut entries = Vec::with_capacity(count);
    for index in 0..count {
        let bad = |reason| ParseError::BadRecord { index, reason };
        let (mut achievement_id, mut this_owner, mut step) = (0, 0, 0);
        let mut values = Vec::new();
        for f in order {
            match f {
                ProgressField::Id => {
                    achievement_id = u32_at(body, at).ok_or(ParseError::LengthMismatch)?;
                    at += 4;
                }
                ProgressField::Owner => {
                    this_owner = u64_at(body, at).ok_or(ParseError::LengthMismatch)?;
                    at += 8;
                }
                ProgressField::Step => {
                    step = *body.get(at).ok_or(ParseError::LengthMismatch)?;
                    at += 1;
                }
                ProgressField::Values => {
                    let n = usize::from(u16_at(body, at).ok_or(ParseError::LengthMismatch)?);
                    at += 2;
                    if n == 0 || n > MAX_PROGRESS_VALUES {
                        return Err(bad("value count out of range"));
                    }
                    values.reserve(n);
                    for _ in 0..n {
                        values.push(u32_at(body, at).ok_or(ParseError::LengthMismatch)?);
                        at += 4;
                    }
                }
            }
        }
        if !ACHIEVEMENT_IDS.contains(&achievement_id) {
            return Err(bad("achievement id out of range"));
        }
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

    /// A completed-steps chunk in the newest known field order.
    pub fn completed_chunk(steps: &[CompletedStep], trailer: &[u8]) -> Vec<u8> {
        completed_chunk_in(COMPLETED_KNOWN[0], steps, trailer)
    }

    pub fn completed_chunk_in(
        order: [CompletedField; 4],
        steps: &[CompletedStep],
        trailer: &[u8],
    ) -> Vec<u8> {
        let mut b = Vec::with_capacity(2 + steps.len() * COMPLETED_RECORD_LEN + trailer.len());
        b.extend_from_slice(&(steps.len() as u16).to_le_bytes());
        for s in steps {
            for f in order {
                match f {
                    CompletedField::Id => b.extend_from_slice(&s.achievement_id.to_le_bytes()),
                    CompletedField::Marker => b.push(1),
                    CompletedField::Step => b.push(s.step),
                    CompletedField::Date => {
                        b.extend_from_slice(&s.completed_at.encode());
                        b.extend_from_slice(&[0, 0]);
                    }
                }
            }
        }
        b.extend_from_slice(trailer);
        b
    }

    /// A progress message in the newest known field order.
    pub fn progress(list: &ProgressList, trailer: &[u8]) -> Vec<u8> {
        progress_in(PROGRESS_KNOWN[0], list, trailer)
    }

    pub fn progress_in(order: [ProgressField; 4], list: &ProgressList, trailer: &[u8]) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(&(list.entries.len() as u16).to_le_bytes());
        for e in &list.entries {
            for f in order {
                match f {
                    ProgressField::Id => b.extend_from_slice(&e.achievement_id.to_le_bytes()),
                    ProgressField::Owner => b.extend_from_slice(&list.owner.to_le_bytes()),
                    ProgressField::Values => {
                        b.extend_from_slice(&(e.values.len() as u16).to_le_bytes());
                        for v in &e.values {
                            b.extend_from_slice(&v.to_le_bytes());
                        }
                    }
                    ProgressField::Step => b.push(e.step),
                }
            }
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
        b[2 + 13] = 2; // marker byte of record 0 (newest order: id, date, step, marker)
        assert!(matches!(
            parse_completed_chunk(&b),
            Err(ParseError::BadRecord { index: 0, .. })
        ));

        let mut b = completed_chunk(&s, &[]);
        b[2 + 14 + 12] = 0; // step of record 1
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
        // Newest order is step, id, values, owner: the second entry's owner comes after entry 1
        // (19 bytes), its step and id (5) and its 5 values (2 + 20).
        let second_owner = 2 + 19 + 5 + 22;
        b[second_owner] ^= 1;
        assert_eq!(parse_progress(&b), Err(ParseError::MixedOwner));

        let b = progress(&p, &[0; 5]);
        assert_eq!(parse_progress(&b), Err(ParseError::LengthMismatch));
        let mut b = progress(&p, &[]);
        b.pop();
        assert_eq!(parse_progress(&b), Err(ParseError::LengthMismatch));
    }

    #[test]
    fn rejects_ids_that_are_no_achievement() {
        // Another 1-entry message fitted the progress layout once, with id 2258698241 and a
        // counter of 0xA1000201; it must not count as a login.
        let mut p = progress_list();
        p.entries.truncate(1);
        p.entries[0].achievement_id = 2_258_698_241;
        assert!(matches!(
            parse_progress(&progress(&p, &[])),
            Err(ParseError::BadRecord { index: 0, .. })
        ));
        let mut s = steps();
        s[0].achievement_id = 999_999;
        assert!(matches!(
            parse_completed_chunk(&completed_chunk(&s, &[])),
            Err(ParseError::BadRecord { index: 0, .. })
        ));
    }

    #[test]
    fn tries_every_field_order() {
        assert_eq!(completed_orders().len(), 24);
        assert_eq!(progress_orders().len(), 24);
        // Enough records that unknown orders are tried too.
        let s: Vec<CompletedStep> = (0..MIN_RECORDS_UNKNOWN_ORDER as u32)
            .map(|i| CompletedStep {
                achievement_id: 1_010_000 + i,
                step: (i % 5 + 1) as u8,
                completed_at: date(),
            })
            .collect();
        let p = ProgressList {
            owner: 4242,
            entries: (0..MIN_RECORDS_UNKNOWN_ORDER as u32)
                .map(|i| ProgressEntry {
                    achievement_id: 4_020_000 + i,
                    step: (i % 3 + 1) as u8,
                    values: (0..i % 4 + 1).collect(),
                })
                .collect(),
        };
        for order in completed_orders() {
            let b = completed_chunk_in(order, &s, &[0x07]);
            assert_eq!(parse_completed_chunk(&b).unwrap(), s, "{order:?}");
        }
        for order in progress_orders() {
            let b = progress_in(order, &p, &[0, 0, 1]);
            assert_eq!(parse_progress(&b).unwrap(), p, "{order:?}");
        }
    }

    #[test]
    fn reads_both_known_client_layouts() {
        // Record 0 of a real chunk, client 350 then 353: id 1010000, step 1, same date.
        let old = "50690f00 0101 e68776ae9aac 0000";
        let new = "50690f00 e68776ae9aac 0000 0101";
        for rec in [old, new] {
            let mut b = vec![1, 0];
            b.extend(rec.split(' ').flat_map(|h| {
                (0..h.len())
                    .step_by(2)
                    .map(move |i| u8::from_str_radix(&h[i..i + 2], 16).unwrap())
            }));
            let steps = parse_completed_chunk(&b).unwrap();
            assert_eq!((steps[0].achievement_id, steps[0].step), (1010000, 1));
        }
    }

    #[test]
    fn short_messages_only_match_known_orders() {
        use CompletedField::*;
        let unknown = [Date, Id, Marker, Step];
        assert!(!COMPLETED_KNOWN.contains(&unknown));
        let s = steps();
        assert!(parse_completed_chunk(&completed_chunk_in(unknown, &s, &[])).is_err());
        for order in COMPLETED_KNOWN {
            assert_eq!(
                parse_completed_chunk(&completed_chunk_in(order, &s, &[])).unwrap(),
                s
            );
        }
    }
}
