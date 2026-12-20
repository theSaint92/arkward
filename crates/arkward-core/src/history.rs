//! A roster's achievement state and the diffs between states.
//!
//! The server stores each roster as a chain of diffs starting from an empty state: diff #0 is the
//! first upload, every later diff holds only what changed. Every op carries the old value as well
//! as the new one, so a chain can be walked forwards ([`apply`]) and backwards ([`revert`]), and
//! [`RosterState::hash`] gives each state an id that the next diff names as its base.
//!
//! Everything here is pure: no I/O, no clock. The server decides when to diff; this module only
//! says what changed.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::datetime::GameDateTime;
use crate::session::LoginSnapshot;

/// (achievement id, step).
pub type StepKey = (u32, u8);

/// Version of the byte layout [`RosterState::hash`] hashes. Bump it if that layout changes.
const HASH_VERSION: u8 = 1;

/// Completion dates this close count as the same: the game's milliseconds jitter between logins
/// (seen: a step at 04:44:18.755 one week and 18.757 the next).
pub const SAME_DATE_MS: i64 = 1000;

/// Milliseconds since 1970-01-01, treating the game's date as UTC (only differences matter here).
fn as_ms(d: &GameDateTime) -> i64 {
    // Days from civil date (Howard Hinnant's algorithm).
    let (y, m) = if d.month <= 2 {
        (i64::from(d.year) - 1, i64::from(d.month) + 9)
    } else {
        (i64::from(d.year), i64::from(d.month) - 3)
    };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * m + 2) / 5 + i64::from(d.day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let secs =
        days * 86_400 + i64::from(d.hour) * 3600 + i64::from(d.minute) * 60 + i64::from(d.second);
    secs * 1000 + i64::from(d.millisecond)
}

/// Whether two completion dates are the same completion.
pub fn same_date(a: &GameDateTime, b: &GameDateTime) -> bool {
    (as_ms(a) - as_ms(b)).abs() < SAME_DATE_MS
}

/// Everything stored about one roster at one point in time.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RosterState {
    /// Completed steps and when the game says each was completed.
    pub steps: BTreeMap<StepKey, GameDateTime>,
    /// Counters of steps not completed yet.
    pub progress: BTreeMap<StepKey, Vec<u32>>,
}

/// What one upload says, decoded. `progress` is `None` when the progress message didn't arrive,
/// which is not the same as "no counters": the stored counters are then left as they are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observed {
    pub steps: BTreeMap<StepKey, GameDateTime>,
    pub progress: Option<BTreeMap<StepKey, Vec<u32>>>,
}

impl Observed {
    pub fn from_snapshot(snap: &LoginSnapshot) -> Self {
        let mut steps = BTreeMap::new();
        for s in &snap.completed {
            // A step appears once per login; if it ever appears twice, the first date wins so
            // the result doesn't depend on chunk order.
            steps
                .entry((s.achievement_id, s.step))
                .or_insert(s.completed_at);
        }
        let progress = snap.progress.as_ref().map(|list| {
            list.entries
                .iter()
                .map(|e| ((e.achievement_id, e.step), e.values.clone()))
                .collect()
        });
        Self { steps, progress }
    }
}

/// One change between two states. Ops of one diff are sorted by [`Op::sort_key`], so the same
/// two states always give the same diff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Op {
    StepCompleted {
        achievement_id: u32,
        step: u8,
        at: GameDateTime,
    },
    /// A completed step disappeared. Should never happen; kept so nothing is lost silently.
    StepGone {
        achievement_id: u32,
        step: u8,
        at: GameDateTime,
    },
    ProgressAdded {
        achievement_id: u32,
        step: u8,
        values: Vec<u32>,
    },
    ProgressChanged {
        achievement_id: u32,
        step: u8,
        old: Vec<u32>,
        new: Vec<u32>,
    },
    /// Usually because the step was completed.
    ProgressGone {
        achievement_id: u32,
        step: u8,
        old: Vec<u32>,
    },
}

impl Op {
    /// Steps before progress, then by achievement and step. A step that is gone sorts before
    /// one completed, so a re-dated step (gone, then completed again) applies in order.
    pub fn sort_key(&self) -> (u8, u32, u8) {
        match *self {
            Op::StepGone {
                achievement_id,
                step,
                ..
            } => (0, achievement_id, step),
            Op::StepCompleted {
                achievement_id,
                step,
                ..
            } => (1, achievement_id, step),
            Op::ProgressAdded {
                achievement_id,
                step,
                ..
            } => (2, achievement_id, step),
            Op::ProgressChanged {
                achievement_id,
                step,
                ..
            } => (3, achievement_id, step),
            Op::ProgressGone {
                achievement_id,
                step,
                ..
            } => (4, achievement_id, step),
        }
    }

    /// The op that undoes this one.
    pub fn inverse(&self) -> Op {
        match self.clone() {
            Op::StepCompleted {
                achievement_id,
                step,
                at,
            } => Op::StepGone {
                achievement_id,
                step,
                at,
            },
            Op::StepGone {
                achievement_id,
                step,
                at,
            } => Op::StepCompleted {
                achievement_id,
                step,
                at,
            },
            Op::ProgressAdded {
                achievement_id,
                step,
                values,
            } => Op::ProgressGone {
                achievement_id,
                step,
                old: values,
            },
            Op::ProgressGone {
                achievement_id,
                step,
                old,
            } => Op::ProgressAdded {
                achievement_id,
                step,
                values: old,
            },
            Op::ProgressChanged {
                achievement_id,
                step,
                old,
                new,
            } => Op::ProgressChanged {
                achievement_id,
                step,
                old: new,
                new: old,
            },
        }
    }
}

impl RosterState {
    /// SHA-256 of a canonical encoding: the same state always has the same hash, however it was
    /// built. Diffs name the hash they start from and the one they produce.
    pub fn hash(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update([HASH_VERSION]);
        h.update((self.steps.len() as u32).to_le_bytes());
        for (&(id, step), at) in &self.steps {
            h.update(id.to_le_bytes());
            h.update([step]);
            h.update(at.encode());
        }
        h.update((self.progress.len() as u32).to_le_bytes());
        for (&(id, step), values) in &self.progress {
            h.update(id.to_le_bytes());
            h.update([step]);
            h.update((values.len() as u16).to_le_bytes());
            for v in values {
                h.update(v.to_le_bytes());
            }
        }
        h.finalize().into()
    }
}

/// What changed from `old` to what an upload `observed`. Empty when nothing changed.
pub fn diff(old: &RosterState, observed: &Observed) -> Vec<Op> {
    let mut ops = Vec::new();
    for (&(achievement_id, step), &at) in &observed.steps {
        match old.steps.get(&(achievement_id, step)) {
            None => ops.push(Op::StepCompleted {
                achievement_id,
                step,
                at,
            }),
            // Sub-second jitter is the same completion: keep the stored date. A real re-date is
            // recorded as the old step gone and the new one completed, so neither date is lost.
            Some(was) if !same_date(was, &at) => {
                ops.push(Op::StepGone {
                    achievement_id,
                    step,
                    at: *was,
                });
                ops.push(Op::StepCompleted {
                    achievement_id,
                    step,
                    at,
                });
            }
            Some(_) => {}
        }
    }
    for (&(achievement_id, step), &at) in &old.steps {
        if !observed.steps.contains_key(&(achievement_id, step)) {
            ops.push(Op::StepGone {
                achievement_id,
                step,
                at,
            });
        }
    }
    if let Some(progress) = &observed.progress {
        for (&(achievement_id, step), values) in progress {
            match old.progress.get(&(achievement_id, step)) {
                None => ops.push(Op::ProgressAdded {
                    achievement_id,
                    step,
                    values: values.clone(),
                }),
                Some(was) if was != values => ops.push(Op::ProgressChanged {
                    achievement_id,
                    step,
                    old: was.clone(),
                    new: values.clone(),
                }),
                Some(_) => {}
            }
        }
        for (&(achievement_id, step), was) in &old.progress {
            if !progress.contains_key(&(achievement_id, step)) {
                ops.push(Op::ProgressGone {
                    achievement_id,
                    step,
                    old: was.clone(),
                });
            }
        }
    }
    ops.sort_by_key(Op::sort_key);
    ops
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ApplyError {
    #[error("op {index}: the state doesn't hold what the op says it replaces ({op:?})")]
    Mismatch { index: usize, op: Op },
}

/// Applies `ops` to `state`. Every op's old value must match the state, so a diff applied to
/// the wrong base fails instead of silently producing a wrong state. On error `state` is left
/// unchanged.
pub fn apply(state: &mut RosterState, ops: &[Op]) -> Result<(), ApplyError> {
    let mut next = state.clone();
    for (index, op) in ops.iter().enumerate() {
        let mismatch = || ApplyError::Mismatch {
            index,
            op: op.clone(),
        };
        match op {
            Op::StepCompleted {
                achievement_id,
                step,
                at,
            } => {
                if next.steps.insert((*achievement_id, *step), *at).is_some() {
                    return Err(mismatch());
                }
            }
            Op::StepGone {
                achievement_id,
                step,
                at,
            } => {
                if next.steps.remove(&(*achievement_id, *step)) != Some(*at) {
                    return Err(mismatch());
                }
            }
            Op::ProgressAdded {
                achievement_id,
                step,
                values,
            } => {
                if next
                    .progress
                    .insert((*achievement_id, *step), values.clone())
                    .is_some()
                {
                    return Err(mismatch());
                }
            }
            Op::ProgressChanged {
                achievement_id,
                step,
                old,
                new,
            } => match next.progress.get_mut(&(*achievement_id, *step)) {
                Some(v) if v == old => *v = new.clone(),
                _ => return Err(mismatch()),
            },
            Op::ProgressGone {
                achievement_id,
                step,
                old,
            } => {
                if next.progress.remove(&(*achievement_id, *step)).as_ref() != Some(old) {
                    return Err(mismatch());
                }
            }
        }
    }
    *state = next;
    Ok(())
}

/// Undoes `ops` (as produced by [`diff`] and applied by [`apply`]), walking history backwards.
pub fn revert(state: &mut RosterState, ops: &[Op]) -> Result<(), ApplyError> {
    let inverse: Vec<Op> = ops.iter().rev().map(Op::inverse).collect();
    apply(state, &inverse)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(day: u8) -> GameDateTime {
        GameDateTime {
            year: 2026,
            month: 12,
            day,
            hour: 20,
            minute: 15,
            second: 0,
            millisecond: 0,
        }
    }

    fn observed(steps: &[(u32, u8, u8)], progress: Option<&[(u32, u8, &[u32])]>) -> Observed {
        Observed {
            steps: steps.iter().map(|&(a, s, d)| ((a, s), date(d))).collect(),
            progress: progress.map(|p| p.iter().map(|&(a, s, v)| ((a, s), v.to_vec())).collect()),
        }
    }

    fn state_of(o: &Observed) -> RosterState {
        RosterState {
            steps: o.steps.clone(),
            progress: o.progress.clone().unwrap_or_default(),
        }
    }

    #[test]
    fn first_upload_is_all_additions_and_rebuilds_the_state() {
        let o = observed(
            &[(1, 1, 3), (1, 2, 4)],
            Some(&[(1, 3, &[50]), (2, 1, &[1, 0])]),
        );
        let ops = diff(&RosterState::default(), &o);
        assert_eq!(ops.len(), 4);
        let mut s = RosterState::default();
        apply(&mut s, &ops).unwrap();
        assert_eq!(s, state_of(&o));
        assert_eq!(s.hash(), state_of(&o).hash());
    }

    #[test]
    fn unchanged_upload_gives_no_ops() {
        let o = observed(&[(1, 1, 3)], Some(&[(1, 2, &[5])]));
        assert!(diff(&state_of(&o), &o).is_empty());
    }

    #[test]
    fn missing_progress_message_keeps_stored_counters() {
        let old = state_of(&observed(&[(1, 1, 3)], Some(&[(1, 2, &[5])])));
        let ops = diff(&old, &observed(&[(1, 1, 3), (1, 2, 9)], None));
        assert_eq!(
            ops,
            vec![Op::StepCompleted {
                achievement_id: 1,
                step: 2,
                at: date(9)
            }]
        );
    }

    #[test]
    fn step_completion_and_counter_changes() {
        let old = state_of(&observed(
            &[(1, 1, 3)],
            Some(&[(1, 2, &[50]), (7, 1, &[1, 0])]),
        ));
        let new = observed(
            &[(1, 1, 3), (1, 2, 9)],
            Some(&[(7, 1, &[1, 1]), (8, 1, &[2])]),
        );
        let ops = diff(&old, &new);
        assert_eq!(
            ops,
            vec![
                Op::StepCompleted {
                    achievement_id: 1,
                    step: 2,
                    at: date(9)
                },
                Op::ProgressAdded {
                    achievement_id: 8,
                    step: 1,
                    values: vec![2]
                },
                Op::ProgressChanged {
                    achievement_id: 7,
                    step: 1,
                    old: vec![1, 0],
                    new: vec![1, 1]
                },
                Op::ProgressGone {
                    achievement_id: 1,
                    step: 2,
                    old: vec![50]
                },
            ]
        );
        let mut s = old.clone();
        apply(&mut s, &ops).unwrap();
        assert_eq!(s, state_of(&new));
        revert(&mut s, &ops).unwrap();
        assert_eq!(s, old);
    }

    #[test]
    fn vanished_and_redated_steps_are_kept_not_dropped() {
        let old = state_of(&observed(&[(1, 1, 3), (2, 1, 4)], None));
        let ops = diff(&old, &observed(&[(1, 1, 5)], None));
        assert_eq!(
            ops,
            vec![
                Op::StepGone {
                    achievement_id: 1,
                    step: 1,
                    at: date(3)
                },
                Op::StepGone {
                    achievement_id: 2,
                    step: 1,
                    at: date(4)
                },
                Op::StepCompleted {
                    achievement_id: 1,
                    step: 1,
                    at: date(5)
                },
            ]
        );
        let mut s = old.clone();
        apply(&mut s, &ops).unwrap();
        assert_eq!(s, state_of(&observed(&[(1, 1, 5)], None)));
        revert(&mut s, &ops).unwrap();
        assert_eq!(s, old);
    }

    #[test]
    fn applying_to_the_wrong_base_fails_and_changes_nothing() {
        let old = state_of(&observed(&[], Some(&[(7, 1, &[1])])));
        let ops = diff(&old, &observed(&[], Some(&[(7, 1, &[2])])));
        let mut other = state_of(&observed(&[], Some(&[(7, 1, &[5])])));
        let before = other.clone();
        assert!(matches!(
            apply(&mut other, &ops),
            Err(ApplyError::Mismatch { index: 0, .. })
        ));
        assert_eq!(other, before);
    }

    #[test]
    fn hash_depends_on_content_only() {
        let a = state_of(&observed(&[(1, 1, 3), (2, 1, 4)], Some(&[(3, 1, &[1, 2])])));
        let mut b = RosterState::default();
        b.progress.insert((3, 1), vec![1, 2]);
        b.steps.insert((2, 1), date(4));
        b.steps.insert((1, 1), date(3));
        assert_eq!(a.hash(), b.hash());
        b.progress.insert((3, 1), vec![2, 1]);
        assert_ne!(a.hash(), b.hash());
        assert_ne!(RosterState::default().hash(), a.hash());
    }

    #[test]
    fn ops_serialize_with_a_kind_tag() {
        let op = Op::ProgressChanged {
            achievement_id: 7,
            step: 1,
            old: vec![1],
            new: vec![2],
        };
        let json = serde_json::to_string(&op).unwrap();
        assert!(json.starts_with(r#"{"kind":"progress_changed""#), "{json}");
        assert_eq!(serde_json::from_str::<Op>(&json).unwrap(), op);
    }

    #[test]
    fn millisecond_jitter_is_not_a_change() {
        let old = state_of(&observed(&[(1, 2, 14)], None));
        let mut jitter = observed(&[(1, 2, 14)], None);
        jitter.steps.get_mut(&(1, 2)).unwrap().millisecond = 2;
        assert!(diff(&old, &jitter).is_empty());
        jitter.steps.get_mut(&(1, 2)).unwrap().second = 5;
        assert_eq!(diff(&old, &jitter).len(), 2, "5 seconds apart is a re-date");
    }

    #[test]
    fn same_date_across_midnight_and_month_ends() {
        let a = GameDateTime {
            year: 2026,
            month: 12,
            day: 31,
            hour: 23,
            minute: 59,
            second: 59,
            millisecond: 700,
        };
        let b = GameDateTime {
            year: 2027,
            month: 1,
            day: 1,
            hour: 0,
            minute: 0,
            second: 0,
            millisecond: 100,
        };
        assert!(same_date(&a, &b));
        let c = GameDateTime {
            year: 2024,
            month: 2,
            day: 29,
            hour: 0,
            minute: 0,
            second: 0,
            millisecond: 0,
        };
        let d = GameDateTime {
            year: 2024,
            month: 3,
            day: 1,
            ..c
        };
        assert!(!same_date(&c, &d));
        assert_eq!(as_ms(&d) - as_ms(&c), 86_400_000);
    }
}
