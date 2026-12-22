//! Collects the achievement messages of one character login into a snapshot.
//!
//! At login the game sends the progress message followed by the completed-steps chunks (up to 1000
//! records each) within about a second. A login is complete when a chunk shorter than 1000 records
//! arrives, or, if the total happens to be a multiple of 1000, when no further chunk arrives
//! within [`IDLE_FINISH_MS`].
//!
//! The character's name comes from a message sent shortly before (see [`crate::character`]): the
//! collector keeps the last few messages with one name and picks the newest that holds the owner.
//!
//! Time is passed in by the caller (milliseconds on any monotonic clock), so this is easy to test
//! and replay.

use std::collections::VecDeque;

use crate::achievements::{CompletedStep, ProgressList};
use crate::character::{has_owner, names, roster_names, single_name, MAX_MESSAGE};
use crate::detect::{classify, Detected};
use serde::Serialize;

/// Finish an open login after this long without a new chunk.
pub const IDLE_FINISH_MS: u64 = 3_000;
/// A name message older than this before the login doesn't belong to it.
const NAME_MAX_AGE_MS: u64 = 120_000;
/// How many recent one-name messages are kept.
const NAME_CANDIDATES: usize = 4;
/// Character-list messages older than this before the login are ignored (the character-select
/// screen may stay open a while).
const LIST_MAX_AGE_MS: u64 = 30 * 60_000;
/// How many recent several-name messages are kept as character-list candidates.
const LIST_CANDIDATES: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LoginSnapshot {
    /// From the progress message; `None` if it didn't arrive.
    pub owner: Option<u64>,
    pub completed: Vec<CompletedStep>,
    pub progress: Option<ProgressList>,
    /// The character that logged in, when the world-entry message was seen.
    pub character: Option<String>,
    /// All characters of the roster, from the character-select screen, in the order seen.
    /// Empty when those messages weren't seen.
    pub roster_characters: Vec<String>,
    /// The matching payloads exactly as nineveh delivered them, in arrival order. This is what
    /// gets uploaded: the server decodes them itself.
    #[serde(skip)]
    pub raw_payloads: Vec<Vec<u8>>,
    /// The messages the character and its roster's names came from (world entry, character
    /// list), as delivered. Not needed to read the login; uploaded so the roster's identity in
    /// them (where the game server is, for one) can be worked out from real logins.
    #[serde(skip)]
    pub context_payloads: Vec<Vec<u8>>,
    pub first_ms: u64,
    pub last_ms: u64,
}

#[derive(Debug, Default)]
pub struct LoginCollector {
    open: Option<LoginSnapshot>,
    /// Progress that arrived before the first chunk; it belongs to the next login.
    pending_progress: Option<(u64, ProgressList, Vec<u8>)>,
    /// Recent messages with exactly one name: (time, name, payload), oldest first.
    names: VecDeque<(u64, String, Vec<u8>)>,
    /// Recent messages with several names: (time, payload), oldest first.
    lists: VecDeque<(u64, Vec<u8>)>,
}

impl LoginCollector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds one IPC payload. Returns a snapshot when a login completes.
    pub fn push(&mut self, now_ms: u64, payload: &[u8]) -> Option<LoginSnapshot> {
        let mut finished = self.poll(now_ms);
        let Some(detected) = classify(payload) else {
            if payload.first() == Some(&4) && payload.len() <= MAX_MESSAGE {
                if let Some(name) = single_name(payload) {
                    if self.names.len() == NAME_CANDIDATES {
                        self.names.pop_front();
                    }
                    self.names.push_back((now_ms, name, payload.to_vec()));
                } else if names(payload).len() >= 2 {
                    if self.lists.len() == LIST_CANDIDATES {
                        self.lists.pop_front();
                    }
                    self.lists.push_back((now_ms, payload.to_vec()));
                }
            }
            return finished;
        };
        match detected {
            Detected::Progress { list, .. } => {
                // A new progress message always starts a new login; close any open one first.
                if let Some(s) = self.open.take() {
                    finished = finished.or(Some(s));
                }
                self.pending_progress = Some((now_ms, list, payload.to_vec()));
            }
            Detected::CompletedChunk { steps, is_last, .. } => {
                let snap = self.open.get_or_insert_with(|| {
                    let mut s = LoginSnapshot {
                        owner: None,
                        completed: Vec::new(),
                        progress: None,
                        character: None,
                        roster_characters: Vec::new(),
                        raw_payloads: Vec::new(),
                        context_payloads: Vec::new(),
                        first_ms: now_ms,
                        last_ms: now_ms,
                    };
                    if let Some((at, list, raw)) = self.pending_progress.take() {
                        s.owner = Some(list.owner);
                        s.progress = Some(list);
                        s.raw_payloads.push(raw);
                        s.first_ms = at;
                    }
                    if let Some(owner) = s.owner {
                        if let Some((_, n, p)) = self.names.iter().rev().find(|(t, _, p)| {
                            now_ms.saturating_sub(*t) <= NAME_MAX_AGE_MS && has_owner(p, owner)
                        }) {
                            s.character = Some(n.clone());
                            s.context_payloads.push(p.clone());
                        }
                    }
                    if let Some(owner) = s.owner {
                        let mut all: Vec<String> = Vec::new();
                        for (t, p) in &self.lists {
                            if now_ms.saturating_sub(*t) > LIST_MAX_AGE_MS {
                                continue;
                            }
                            let Some(found) = roster_names(p, owner) else {
                                continue;
                            };
                            if !found.is_empty() && !s.context_payloads.contains(p) {
                                s.context_payloads.push(p.clone());
                            }
                            for n in found {
                                if !all.contains(&n) {
                                    all.push(n);
                                }
                            }
                        }
                        if let Some(c) = &s.character {
                            if !all.is_empty() && !all.contains(c) {
                                all.push(c.clone());
                            }
                        }
                        s.roster_characters = all;
                    }
                    self.names.clear();
                    self.lists.clear();
                    s
                });
                snap.completed.extend(steps);
                snap.raw_payloads.push(payload.to_vec());
                snap.last_ms = now_ms;
                if is_last {
                    return finished.or_else(|| self.open.take());
                }
            }
        }
        finished
    }

    /// Call periodically: finishes a login whose chunks stopped arriving.
    pub fn poll(&mut self, now_ms: u64) -> Option<LoginSnapshot> {
        match &self.open {
            Some(s) if now_ms.saturating_sub(s.last_ms) >= IDLE_FINISH_MS => self.open.take(),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::achievements::{build, ProgressEntry, COMPLETED_CHUNK_MAX};
    use crate::datetime::GameDateTime;

    const HDR: [u8; 21] = [4; 21];

    fn date() -> GameDateTime {
        GameDateTime {
            year: 2026,
            month: 6,
            day: 1,
            hour: 10,
            minute: 0,
            second: 0,
            millisecond: 0,
        }
    }

    fn chunk(first_id: u32, n: usize) -> Vec<u8> {
        let steps: Vec<_> = (0..n as u32)
            .map(|i| CompletedStep {
                achievement_id: first_id + i,
                step: 1,
                completed_at: date(),
            })
            .collect();
        [&HDR[..], &build::completed_chunk(&steps, &[1])].concat()
    }

    fn progress() -> Vec<u8> {
        let list = ProgressList {
            owner: 7,
            entries: vec![ProgressEntry {
                achievement_id: 1_010_009,
                step: 2,
                values: vec![3],
            }],
        };
        [&HDR[..], &build::progress(&list, &[0, 0, 1])].concat()
    }

    #[test]
    fn collects_progress_and_chunks_until_short_chunk() {
        let mut c = LoginCollector::new();
        assert_eq!(c.push(0, &progress()), None);
        assert_eq!(c.push(5, b"some unrelated packet"), None);
        assert_eq!(c.push(10, &chunk(1_000_000, COMPLETED_CHUNK_MAX)), None);
        let snap = c.push(20, &chunk(2_000_000, 91)).expect("login complete");
        assert_eq!(snap.owner, Some(7));
        assert_eq!(snap.completed.len(), COMPLETED_CHUNK_MAX + 91);
        assert_eq!(snap.raw_payloads.len(), 3);
        assert_eq!((snap.first_ms, snap.last_ms), (0, 20));
        assert_eq!(c.poll(100_000), None);
    }

    #[test]
    fn finishes_after_idle_when_total_is_a_multiple_of_1000() {
        let mut c = LoginCollector::new();
        assert_eq!(c.push(0, &chunk(1_000_000, COMPLETED_CHUNK_MAX)), None);
        assert_eq!(c.poll(IDLE_FINISH_MS - 1), None);
        let snap = c.poll(IDLE_FINISH_MS).expect("finished by idle");
        assert_eq!(snap.owner, None);
        assert_eq!(snap.completed.len(), COMPLETED_CHUNK_MAX);
    }
}
