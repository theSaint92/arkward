//! Development tool: replays a Wireshark loopback capture of nineveh's IPC traffic and prints what
//! the app would detect.
//!
//! Usage: arkward-replay <capture.pcapng> [--port 6971] [--json]

use arkward_core::replay::replay_capture;
use std::collections::BTreeSet;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let mut path = None;
    let mut port = None;
    let mut json = false;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--json" => json = true,
            "--port" => port = args.next().and_then(|p| p.parse().ok()),
            "-h" | "--help" => {
                eprintln!("usage: arkward-replay <capture.pcapng> [--port 6971] [--json]");
                return ExitCode::SUCCESS;
            }
            _ => path = Some(a),
        }
    }
    let Some(path) = path else {
        eprintln!("usage: arkward-replay <capture.pcapng> [--port 6971] [--json]");
        return ExitCode::from(2);
    };
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("cannot read {path}: {e}");
            return ExitCode::from(1);
        }
    };
    let result = match replay_capture(&bytes, port) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("cannot parse {path}: {e}");
            return ExitCode::from(1);
        }
    };

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&result.snapshots).expect("serializable")
        );
        return ExitCode::SUCCESS;
    }

    println!("IPC messages: {}", result.frames);
    println!("logins detected: {}", result.snapshots.len());
    for (i, s) in result.snapshots.iter().enumerate() {
        let achievements: BTreeSet<u32> = s.completed.iter().map(|c| c.achievement_id).collect();
        let progress = s.progress.as_ref().map_or(0, |p| p.entries.len());
        let raw: usize = s.raw_payloads.iter().map(Vec::len).sum();
        println!(
            "  #{}: {} completed steps across {} achievements, {} progress entries, {} raw messages ({} bytes), {} ms",
            i + 1,
            s.completed.len(),
            achievements.len(),
            progress,
            s.raw_payloads.len(),
            raw,
            s.last_ms - s.first_ms
        );
    }
    if result.snapshots.is_empty() {
        println!("no achievement data found (was a character login inside the capture?)");
    }
    ExitCode::SUCCESS
}
