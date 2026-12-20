//! Finds the achievement messages inside nineveh IPC payloads by their shape.
//!
//! An IPC payload is nineveh's own header (not decoded yet) followed by the game packet. We don't
//! rely on the header length or the game's packet type number: we try each possible start
//! offset for the record count and accept the payload only if the strict parsers in
//! [`crate::achievements`] consume it exactly. Random data practically never passes, because every
//! record must have a valid date, marker bytes and zero padding.

use crate::achievements::{
    parse_completed_chunk, parse_progress, CompletedStep, ProgressList, COMPLETED_CHUNK_MAX,
};
use serde::Serialize;

/// Largest nineveh + game header we search through before the record count.
/// (Observed: the count starts at byte 21 of the payload.)
pub const MAX_HEADER: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Detected {
    CompletedChunk {
        /// Where the record count starts inside the payload.
        body_offset: usize,
        steps: Vec<CompletedStep>,
        /// The game sends full chunks of 1000 records; a shorter chunk is the last one.
        is_last: bool,
    },
    Progress {
        body_offset: usize,
        list: ProgressList,
    },
}

/// Classifies one IPC payload. Returns `None` for everything that is not an achievement message.
pub fn classify(payload: &[u8]) -> Option<Detected> {
    let last_offset = MAX_HEADER.min(payload.len().saturating_sub(2));
    for body_offset in 0..=last_offset {
        let body = &payload[body_offset..];
        if let Ok(steps) = parse_completed_chunk(body) {
            let is_last = steps.len() < COMPLETED_CHUNK_MAX;
            return Some(Detected::CompletedChunk {
                body_offset,
                steps,
                is_last,
            });
        }
        if let Ok(list) = parse_progress(body) {
            return Some(Detected::Progress { body_offset, list });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::achievements::{build, ProgressEntry};
    use crate::datetime::GameDateTime;

    fn header(len: usize) -> Vec<u8> {
        // Arbitrary header bytes, shaped like nineveh's (starts with small tags).
        (0..len)
            .map(|i| (i as u8).wrapping_mul(37).wrapping_add(4))
            .collect()
    }

    fn date() -> GameDateTime {
        GameDateTime {
            year: 2026,
            month: 3,
            day: 31,
            hour: 14,
            minute: 51,
            second: 58,
            millisecond: 0,
        }
    }

    #[test]
    fn finds_completed_chunk_behind_header() {
        let steps: Vec<_> = (1..=5)
            .map(|i| CompletedStep {
                achievement_id: 1_000_000 + i,
                step: 1,
                completed_at: date(),
            })
            .collect();
        let mut payload = header(21);
        payload.extend(build::completed_chunk(&steps, &[0x01]));
        match classify(&payload) {
            Some(Detected::CompletedChunk {
                body_offset,
                steps: got,
                is_last,
            }) => {
                assert_eq!(body_offset, 21);
                assert_eq!(got, steps);
                assert!(is_last);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn full_chunk_is_not_last() {
        let steps: Vec<_> = (0..COMPLETED_CHUNK_MAX as u32)
            .map(|i| CompletedStep {
                achievement_id: 1_000_000 + i,
                step: 1,
                completed_at: date(),
            })
            .collect();
        let mut payload = header(21);
        payload.extend(build::completed_chunk(&steps, &[0x01]));
        assert!(matches!(
            classify(&payload),
            Some(Detected::CompletedChunk { is_last: false, .. })
        ));
    }

    #[test]
    fn finds_progress_behind_header() {
        let list = ProgressList {
            owner: 99,
            entries: vec![ProgressEntry {
                achievement_id: 6130335,
                step: 3,
                values: vec![50],
            }],
        };
        let mut payload = header(21);
        payload.extend(build::progress(&list, &[0, 0, 1]));
        assert!(
            matches!(classify(&payload), Some(Detected::Progress { body_offset: 21, list: l }) if l == list)
        );
    }

    #[test]
    fn ignores_other_traffic() {
        // Pseudo-random payloads of many sizes, like movement or chat packets.
        let mut x: u32 = 0x1234_5678;
        for len in 0..600 {
            let payload: Vec<u8> = (0..len)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 17;
                    x ^= x << 5;
                    x as u8
                })
                .collect();
            assert_eq!(classify(&payload), None, "false positive at len {len}");
        }
        assert_eq!(classify(&[]), None);
        assert_eq!(classify(&[0; 300]), None);
    }
}
