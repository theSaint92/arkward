//! Framing of nineveh's IPC stream (127.0.0.1:6971 by default).
//!
//! Every message is a `u32` little-endian length followed by that many payload bytes. The payload
//! format itself (nineveh's header, then the game packet) is only partly known, see
//! `docs/protocol.md`. The handshake a client sends first is not captured yet, so this module
//! only reads; it never writes anything to nineveh.

use thiserror::Error;

/// Default address LOA Logs starts nineveh on (`nineveh.exe --ipc-port 6971`).
pub const DEFAULT_PORT: u16 = 6971;

/// Largest message we accept. The biggest seen at login is about 35 KB; anything near this limit
/// means we lost sync with the stream.
pub const MAX_FRAME_LEN: usize = 16 * 1024 * 1024;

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

    #[test]
    fn rejects_absurd_length() {
        let mut r = FrameReader::new();
        r.push(&u32::MAX.to_le_bytes());
        assert_eq!(r.next_frame(), Err(FrameError::TooLarge(u32::MAX as usize)));
    }
}
