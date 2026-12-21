//! Platform-independent core of Arkward.
//!
//! - [`ipc`]: framing of nineveh's local IPC stream (read-only).
//! - [`detect`]: finds the achievement messages by shape, independent of packet type numbers.
//! - [`achievements`] and [`datetime`]: strict parsers for the message layouts.
//! - [`session`]: groups one character login's messages into a [`session::LoginSnapshot`].
//! - [`tap`]: rebuilds nineveh's stream from captured loopback packets (how the app reads it).
//! - `pcapng` (feature `replay`): replays Wireshark loopback captures for development.
//!
//! Nothing in this crate sends data to the game or to nineveh.

pub mod achievements;
pub mod character;
pub mod datetime;
pub mod detect;
pub mod history;
pub mod ipc;
pub mod session;
pub mod tap;

#[cfg(feature = "replay")]
pub mod pcapng;

#[cfg(feature = "replay")]
pub mod replay {
    //! Runs a capture file through the same pipeline the app uses: tap, then login collector.

    use crate::ipc::DEFAULT_PORT;
    use crate::pcapng::{packets, PcapError};
    use crate::session::{LoginCollector, LoginSnapshot};
    use crate::tap::{parse_frame, Tap};

    #[derive(Debug, Default)]
    pub struct ReplayResult {
        pub frames: usize,
        pub resyncs: u64,
        pub snapshots: Vec<LoginSnapshot>,
    }

    pub fn replay_capture(bytes: &[u8], port: Option<u16>) -> Result<ReplayResult, PcapError> {
        replay_capture_from(bytes, port, 0)
    }

    /// Like [`replay_capture`], but ignores the first `skip` packets that nineveh sent, as if
    /// the app had started while LOA Logs was already connected.
    pub fn replay_capture_from(
        bytes: &[u8],
        port: Option<u16>,
        skip: usize,
    ) -> Result<ReplayResult, PcapError> {
        let port = port.unwrap_or(DEFAULT_PORT);
        let mut tap = Tap::new(port);
        let mut collector = LoginCollector::new();
        let mut result = ReplayResult::default();
        let mut frames = Vec::new();
        let mut skipped = 0;
        let mut last_ms = 0;
        for pkt in packets(bytes)? {
            let Some(seg) = parse_frame(u32::from(pkt.link_type), pkt.data) else {
                continue;
            };
            if seg.src_port == port && skipped < skip {
                skipped += 1;
                continue;
            }
            let now_ms = pkt.ts_ns / 1_000_000;
            last_ms = now_ms;
            tap.push(&seg, &mut frames);
            for payload in frames.drain(..) {
                result.frames += 1;
                if let Some(s) = collector.push(now_ms, &payload) {
                    result.snapshots.push(s);
                }
            }
        }
        if let Some(s) = collector.poll(last_ms.saturating_add(u64::MAX / 2)) {
            result.snapshots.push(s);
        }
        result.resyncs = tap.resyncs();
        Ok(result)
    }
}
