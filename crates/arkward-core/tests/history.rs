//! Diffs two real captures of the same roster (not in the repo). Run with
//! `ARKWARD_TEST_DIFF=older.pcapng,newer.pcapng cargo test -p arkward-core --features replay --test history -- --nocapture`.
#![cfg(feature = "replay")]

use arkward_core::history::{apply, diff, revert, Observed, Op, RosterState};
use arkward_core::replay::replay_capture;

fn login(path: &str) -> Observed {
    let bytes = std::fs::read(path).expect("read capture");
    let r = replay_capture(&bytes, None).expect("parse capture");
    let snap = r.snapshots.last().expect("no login in capture");
    Observed::from_snapshot(snap)
}

#[test]
fn real_captures_chain_and_walk_back() {
    let Ok(paths) = std::env::var("ARKWARD_TEST_DIFF") else {
        eprintln!("skipped: ARKWARD_TEST_DIFF not set");
        return;
    };
    let (a, b) = paths.split_once(',').expect("two comma-separated paths");
    let (older, newer) = (login(a), login(b));

    // Diff #0: empty state to the first upload.
    let mut state = RosterState::default();
    let first = diff(&state, &older);
    apply(&mut state, &first).unwrap();
    let h1 = state.hash();

    // Diff #1: only what changed.
    let second = diff(&state, &newer);
    let count = |f: fn(&Op) -> bool| second.iter().filter(|o| f(o)).count();
    eprintln!(
        "diff #0: {} ops; diff #1: {} ops: {} steps completed, {} counters changed, {} added, {} gone, {} steps gone",
        first.len(),
        second.len(),
        count(|o| matches!(o, Op::StepCompleted { .. })),
        count(|o| matches!(o, Op::ProgressChanged { .. })),
        count(|o| matches!(o, Op::ProgressAdded { .. })),
        count(|o| matches!(o, Op::ProgressGone { .. })),
        count(|o| matches!(o, Op::StepGone { .. })),
    );
    apply(&mut state, &second).unwrap();
    assert!(diff(&state, &newer).is_empty(), "newer state reached");
    assert_ne!(state.hash(), h1);

    // Walk back to the first state, then to empty.
    revert(&mut state, &second).unwrap();
    assert_eq!(state.hash(), h1);
    revert(&mut state, &first).unwrap();
    assert_eq!(state, RosterState::default());
}
