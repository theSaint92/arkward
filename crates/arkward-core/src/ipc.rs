//! Framing of nineveh's IPC stream (127.0.0.1:6971 by default).
//!
//! Every message is a `u32` little-endian length followed by that many payload bytes. The payload
//! format itself (nineveh's header, then the game packet) is only partly known, see
//! `docs/protocol.md`.
//!
//! Arkward doesn't connect to nineveh today: nineveh accepts only one client (LOA Logs), so the app
//! reads the same stream from captured packets (see [`crate::tap`]). [`HANDSHAKE`] records the
//! notify-only handshake for the day nineveh accepts more clients; nothing sends it now.

use thiserror::Error;

/// Default address LOA Logs starts nineveh on (`nineveh.exe --ipc-port 6971`).
pub const DEFAULT_PORT: u16 = 6971;

/// Largest message we accept. The biggest seen at login is about 35 KB; anything near this limit
/// means we lost sync with the stream.
pub const MAX_FRAME_LEN: usize = 16 * 1024 * 1024;

/// Arkward's handshake payload: `notify` = all packets, `modify` = empty.
///
/// Layout, read from LOA Logs' handshake (`00 01 00 00 03 00` then three `u16` LE opcodes, sorted
/// ascending as a `BTreeSet` is): message tag `00` (Handshake), `01 00` (notify: all), `00` (modify:
/// include only...), `u16` LE count, opcodes. Ours is the same with count 0 and no opcodes, so
/// nineveh never holds a packet for us. If the reading were wrong the message would be malformed
/// and nineveh would refuse it; it can't turn into a non-empty `modify` list.
pub const HANDSHAKE: [u8; 6] = [0x00, 0x01, 0x00, 0x00, 0x00, 0x00];

/// [`HANDSHAKE`] with its length prefix, ready to write to the socket.
pub fn handshake_frame() -> Vec<u8> {
    let mut f = (HANDSHAKE.len() as u32).to_le_bytes().to_vec();
    f.extend_from_slice(&HANDSHAKE);
    f
}

/// What a message from nineveh is, by its first payload byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerMessage {
    /// Reply to the handshake; nothing is sent before it.
    HandshakeAck,
    /// Current game connections (`01 00` = none, the game isn't running).
    Connected,
    NewConnection,
    ConnectionClosed,
    /// A copy of a game packet.
    PacketReceived,
    Unknown(u8),
}

impl ServerMessage {
    pub fn of(payload: &[u8]) -> Option<Self> {
        Some(match *payload.first()? {
            0 => Self::HandshakeAck,
            1 => Self::Connected,
            2 => Self::NewConnection,
            3 => Self::ConnectionClosed,
            4 => Self::PacketReceived,
            t => Self::Unknown(t),
        })
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum FrameError {
    #[error("frame length {0} exceeds the {MAX_FRAME_LEN} byte limit")]
    TooLarge(usize),
}

/// Splits a byte stream into frames. Feed it bytes as they arrive, in any chunk sizes.
#[derive(Debug, Default)]
pub struct FrameReader {
    buf: Vec<u8>,
    start: usize,
}

impl FrameReader {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// Returns the next complete frame's payload, `Ok(None)` if more bytes are needed.
    /// After an error the stream can't be trusted any more: reconnect.
    pub fn next_frame(&mut self) -> Result<Option<Vec<u8>>, FrameError> {
        let avail = &self.buf[self.start..];
        if avail.len() < 4 {
            self.compact();
            return Ok(None);
        }
        let len = u32::from_le_bytes([avail[0], avail[1], avail[2], avail[3]]) as usize;
        if len > MAX_FRAME_LEN {
            return Err(FrameError::TooLarge(len));
        }
        if avail.len() < 4 + len {
            self.compact();
            return Ok(None);
        }
        let payload = avail[4..4 + len].to_vec();
        self.start += 4 + len;
        Ok(Some(payload))
    }

    /// Bytes received but not yet returned as a frame.
    pub fn pending(&self) -> usize {
        self.buf.len() - self.start
    }

    fn compact(&mut self) {
        if self.start > 0 {
            self.buf.drain(..self.start);
            self.start = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(payload: &[u8]) -> Vec<u8> {
        let mut f = (payload.len() as u32).to_le_bytes().to_vec();
        f.extend_from_slice(payload);
        f
    }

    #[test]
    fn splits_frames_across_arbitrary_chunks() {
        let mut stream = frame(b"hello");
        stream.extend(frame(b""));
        stream.extend(frame(&[7; 300]));
        for chunk in [1, 2, 3, 7, 64, stream.len()] {
            let mut r = FrameReader::new();
            let mut got = Vec::new();
            for c in stream.chunks(chunk) {
                r.push(c);
                while let Some(f) = r.next_frame().unwrap() {
                    got.push(f);
                }
            }
            assert_eq!(
                got,
                vec![b"hello".to_vec(), vec![], vec![7; 300]],
                "chunk size {chunk}"
            );
            assert_eq!(r.pending(), 0);
        }
    }

    /// LOA Logs' handshake from a capture: same prefix, three modify opcodes.
    const LOA_LOGS_HANDSHAKE: [u8; 12] = [
        0x00, 0x01, 0x00, 0x00, 0x03, 0x00, 0x1f, 0x18, 0xb3, 0x75, 0x17, 0xc0,
    ];

    #[test]
    fn handshake_is_loa_logs_with_empty_modify() {
        // Same tag and notify part; the modify count is the only difference besides the opcodes.
        assert_eq!(HANDSHAKE[..4], LOA_LOGS_HANDSHAKE[..4]);
        assert_eq!(
            u16::from_le_bytes([LOA_LOGS_HANDSHAKE[4], LOA_LOGS_HANDSHAKE[5]]),
            3
        );
        let opcodes: Vec<u16> = LOA_LOGS_HANDSHAKE[6..]
            .chunks(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        assert!(
            opcodes.is_sorted(),
            "a BTreeSet serializes sorted: {opcodes:?}"
        );
        assert_eq!(u16::from_le_bytes([HANDSHAKE[4], HANDSHAKE[5]]), 0);
        assert_eq!(HANDSHAKE.len(), 6);
        assert_eq!(handshake_frame(), [6, 0, 0, 0, 0, 1, 0, 0, 0, 0]);
    }

    #[test]
    fn classifies_server_messages() {
        // Replies seen right after LOA Logs' handshake, game not running.
        assert_eq!(
            ServerMessage::of(&[0x00]),
            Some(ServerMessage::HandshakeAck)
        );
        assert_eq!(
            ServerMessage::of(&[0x01, 0x00]),
            Some(ServerMessage::Connected)
        );
        assert_eq!(
            ServerMessage::of(&[0x04, 0x1a]),
            Some(ServerMessage::PacketReceived)
        );
        assert_eq!(ServerMessage::of(&[0x09]), Some(ServerMessage::Unknown(9)));
        assert_eq!(ServerMessage::of(&[]), None);
    }

    #[test]
    fn rejects_absurd_length() {
        let mut r = FrameReader::new();
        r.push(&u32::MAX.to_le_bytes());
        assert_eq!(r.next_frame(), Err(FrameError::TooLarge(u32::MAX as usize)));
    }
}
