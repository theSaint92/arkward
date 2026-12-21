//! Replays a real capture through the full pipeline.
//!
//! Real captures contain a player's achievement history, so they never go into this public repo.
//! Point the test at one with environment variables; without them the test is skipped:
//!
//!   ARKWARD_TEST_CAPTURE=/path/to/capture.pcapng
//!   ARKWARD_TEST_EXPECT=/path/to/expect.json   (optional, also kept outside the repo)
//!
//! expect.json:
//! {
//!   "logins": 1,
//!   "completed_steps": 3091,
//!   "progress_entries": 303,
//!   "character": "Name",
//!   "roster_characters": 15,
//!   "progress": [ { "achievement_id": 6130335, "step": 3, "values": [50] } ]
//! }
//!
//! Run: cargo test -p arkward-core --features replay -- --nocapture

#![cfg(feature = "replay")]

use arkward_core::replay::{replay_capture, replay_capture_from};
use std::collections::HashMap;

#[test]
fn real_capture_is_consistent() {
    let Ok(path) = std::env::var("ARKWARD_TEST_CAPTURE") else {
        eprintln!("skipped: ARKWARD_TEST_CAPTURE not set");
        return;
    };
    let bytes = std::fs::read(&path).expect("read capture");
    let result = replay_capture(&bytes, None).expect("parse capture");
    assert!(!result.snapshots.is_empty(), "no login found in {path}");

    for s in &result.snapshots {
        assert!(!s.completed.is_empty());
        // Every progress entry must be for a step that isn't completed yet.
        let mut max_done: HashMap<u32, u8> = HashMap::new();
        for c in &s.completed {
            let m = max_done.entry(c.achievement_id).or_default();
            *m = (*m).max(c.step);
        }
        if let Some(p) = &s.progress {
            for e in &p.entries {
                let done = max_done.get(&e.achievement_id).copied().unwrap_or(0);
                assert!(
                    e.step > done,
                    "progress for completed step: {e:?} (done {done})"
                );
            }
        }
        eprintln!(
            "login: {} completed steps, {} progress entries, {} raw messages",
            s.completed.len(),
            s.progress.as_ref().map_or(0, |p| p.entries.len()),
            s.raw_payloads.len()
        );
    }

    let Ok(expect_path) = std::env::var("ARKWARD_TEST_EXPECT") else {
        return;
    };
    let expect: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&expect_path).expect("read expect"))
            .expect("expect json");
    let s = &result.snapshots[0];
    if let Some(n) = expect["logins"].as_u64() {
        assert_eq!(result.snapshots.len() as u64, n, "logins");
    }
    if let Some(n) = expect["completed_steps"].as_u64() {
        assert_eq!(s.completed.len() as u64, n, "completed steps");
    }
    if let Some(n) = expect["roster_characters"].as_u64() {
        assert_eq!(s.roster_characters.len() as u64, n, "roster characters");
        if let Some(c) = &s.character {
            assert!(
                s.roster_characters.contains(c),
                "logged-in character is in the list"
            );
        }
    }
    if let Some(name) = expect["character"].as_str() {
        assert_eq!(s.character.as_deref(), Some(name), "character");
    }
    let entries = &s.progress.as_ref().expect("progress message").entries;
    if let Some(n) = expect["progress_entries"].as_u64() {
        assert_eq!(entries.len() as u64, n, "progress entries");
    }
    for want in expect["progress"].as_array().into_iter().flatten() {
        let id = want["achievement_id"].as_u64().unwrap() as u32;
        let step = want["step"].as_u64().unwrap() as u8;
        let values: Vec<u32> = want["values"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap() as u32)
            .collect();
        let got = entries
            .iter()
            .find(|e| e.achievement_id == id && e.step == step);
        assert_eq!(
            got.map(|e| &e.values),
            Some(&values),
            "progress {id} step {step}"
        );
    }
}

/// The app usually starts while LOA Logs is already connected: join the stream at many points
/// before the login and check the login is still read completely.
#[test]
fn real_capture_joined_mid_stream() {
    let Ok(path) = std::env::var("ARKWARD_TEST_CAPTURE") else {
        eprintln!("skipped: ARKWARD_TEST_CAPTURE not set");
        return;
    };
    let bytes = std::fs::read(&path).expect("read capture");
    let full = replay_capture(&bytes, None).expect("parse capture");
    let expected: Vec<usize> = full.snapshots.iter().map(|s| s.completed.len()).collect();
    assert!(!expected.is_empty(), "no login found in {path}");
    for skip in [1, 2, 3, 5, 10, 33, 100, 250, 501] {
        let r = replay_capture_from(&bytes, None, skip).expect("parse capture");
        let got: Vec<usize> = r.snapshots.iter().map(|s| s.completed.len()).collect();
        // Skipping early packets may only lose logins that started before the join point, and
        // the one login the join point falls into may be read partly. Every later login is
        // read completely.
        if got.is_empty() {
            // Joined after the last login. The small skips must still see one.
            assert!(skip > 100, "skip {skip}: login lost");
            eprintln!("skip {skip}: joined after the last login");
            continue;
        }
        let tail = &expected[expected.len() - got.len().min(expected.len())..];
        let ok = got.len() == tail.len() && got[1..] == tail[1..] && got[0] <= tail[0];
        assert!(ok, "skip {skip}: {got:?} vs {expected:?}");
        eprintln!("skip {skip}: {} frames, logins {got:?}", r.frames);
    }
}
