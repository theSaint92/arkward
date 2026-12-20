//! Platform-independent core of Arkward.
//!
//! - [`ipc`]: framing of nineveh's local IPC stream (read-only).
//! - [`detect`]: finds the achievement messages by shape, independent of packet type numbers.
//! - [`achievements`] and [`datetime`]: strict parsers for the message layouts.
//! - [`session`]: groups one character login's messages into a [`session::LoginSnapshot`].
//! - `pcapng` (feature `replay`): replays Wireshark loopback captures for development.
//!
//! Nothing in this crate sends data to the game or to nineveh.

pub mod achievements;
pub mod datetime;
pub mod detect;
pub mod ipc;
pub mod session;

#[cfg(feature = "replay")]
pub mod pcapng;

#[cfg(feature = "replay")]
pub mod replay {
    //! Runs a capture file through the same pipeline the app uses.

    use crate::ipc::{FrameReader, DEFAULT_PORT};
    use crate::pcapng::{read_stream_from_port, PcapError};
    use crate::session::{LoginCollector, LoginSnapshot};

    #[derive(Debug, Default)]
    pub struct ReplayResult {
        pub frames: usize,
        pub snapshots: Vec<LoginSnapshot>,
    }

    pub fn replay_capture(bytes: &[u8], port: Option<u16>) -> Result<ReplayResult, PcapError> {
        let chunks = read_stream_from_port(bytes, port.unwrap_or(DEFAULT_PORT))?;
        let mut reader = FrameReader::new();
        let mut collector = LoginCollector::new();
        let mut result = ReplayResult::default();
        let mut last_ms = 0;
        for chunk in chunks {
            let now_ms = chunk.ts_ns / 1_000_000;
            last_ms = now_ms;
            reader.push(&chunk.data);
            while let Ok(Some(payload)) = reader.next_frame() {
                result.frames += 1;
                if let Some(s) = collector.push(now_ms, &payload) {
                    result.snapshots.push(s);
                }
            }
        }
        if let Some(s) = collector.poll(last_ms.saturating_add(u64::MAX / 2)) {
            result.snapshots.push(s);
        }
        Ok(result)
    }
}
