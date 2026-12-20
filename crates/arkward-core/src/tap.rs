//! Passive tap on nineveh's IPC stream, rebuilt from captured TCP packets.
//!
//! nineveh accepts only one IPC client (LOA Logs), so Arkward doesn't connect to it. Instead the
//! app captures the loopback packets nineveh sends to LOA Logs (with Npcap) and rebuilds the
//! stream here: TCP reassembly per connection, then IPC framing. Nothing is ever sent.
//!
//! The app usually starts while LOA Logs is already connected, so the tap joins in the middle of
//! the stream and has to find where a message starts. nineveh writes each length prefix and each
//! payload separately, so TCP segments start on message boundaries; at each segment start the
//! tap checks whether a chain of plausible messages follows ([`RESYNC_MIN_FRAMES`] in a row) and
//! locks on to the first start that passes. If packets are lost (gap in sequence numbers), it
//! drops what it has and resyncs the same way.

use std::collections::HashMap;

use crate::ipc::FrameReader;

pub const TCP_FIN: u8 = 0x01;
pub const TCP_SYN: u8 = 0x02;
pub const TCP_RST: u8 = 0x04;

/// Messages in a row that must look valid before the tap locks on mid-stream.
pub const RESYNC_MIN_FRAMES: usize = 3;
/// Largest message accepted while resyncing. Login messages are below 40 KB.
const RESYNC_MAX_FRAME: usize = 1024 * 1024;
/// Highest message tag nineveh uses (`04` PacketReceived).
const MAX_TAG: u8 = 4;
/// Out-of-order data kept per connection before declaring packets lost. Loopback traffic is
/// hardly ever reordered, and a packet the capture dropped never comes back, so this is small.
const MAX_OUT_OF_ORDER: usize = 256 * 1024;
const MAX_OUT_OF_ORDER_SEGMENTS: usize = 64;
/// Data kept per connection while looking for a message start.
const MAX_UNSYNCED: usize = 4 * 1024 * 1024;

/// One captured TCP segment (IPv4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TcpSegment<'a> {
    pub src_port: u16,
    pub dst_port: u16,
    pub seq: u32,
    pub flags: u8,
    pub payload: &'a [u8],
}

/// Extracts the TCP segment from a captured frame. `link_type` is the pcap link type: 0
/// (NULL/loopback, what Npcap's loopback adapter uses), 1 (Ethernet), 12/101/228 (raw IPv4).
pub fn parse_frame(link_type: u32, frame: &[u8]) -> Option<TcpSegment<'_>> {
    let ip = match link_type {
        0 => frame.get(4..)?,
        1 => {
            if frame.get(12..14)? != [0x08, 0x00] {
                return None;
            }
            frame.get(14..)?
        }
        12 | 101 | 228 => frame,
        _ => return None,
    };
    if ip.first()? >> 4 != 4 || *ip.get(9)? != 6 {
        return None;
    }
    let ihl = usize::from(ip[0] & 0x0F) * 4;
    let total = usize::from(u16::from_be_bytes([*ip.get(2)?, *ip.get(3)?]));
    let tcp = ip.get(ihl..total.min(ip.len()))?;
    let off = usize::from(tcp.get(12)? >> 4) * 4;
    Some(TcpSegment {
        src_port: u16::from_be_bytes([*tcp.first()?, *tcp.get(1)?]),
        dst_port: u16::from_be_bytes([*tcp.get(2)?, *tcp.get(3)?]),
        seq: u32::from_be_bytes(tcp.get(4..8)?.try_into().ok()?),
        flags: *tcp.get(13)?,
        payload: tcp.get(off..)?,
    })
}

/// Rebuilds nineveh → client streams and returns their IPC message payloads.
#[derive(Debug)]
pub struct Tap {
    server_port: u16,
    /// By client port.
    flows: HashMap<u16, Flow>,
    resyncs: u64,
}

impl Tap {
    pub fn new(server_port: u16) -> Self {
        Self {
            server_port,
            flows: HashMap::new(),
            resyncs: 0,
        }
    }

    /// Feeds one captured segment; complete messages are appended to `out`.
    pub fn push(&mut self, seg: &TcpSegment<'_>, out: &mut Vec<Vec<u8>>) {
        if seg.src_port == self.server_port {
            let client = seg.dst_port;
            if seg.flags & TCP_SYN != 0 {
                // nineveh accepting a new connection: we see it from the very start.
                self.flows
                    .insert(client, Flow::from_start(seg.seq.wrapping_add(1)));
                return;
            }
            let flow = self.flows.entry(client).or_default();
            flow.accept(seg.seq, seg.payload, out);
            self.resyncs += std::mem::take(&mut flow.lost);
            if seg.flags & (TCP_FIN | TCP_RST) != 0 {
                self.flows.remove(&client);
            }
        } else if seg.dst_port == self.server_port && seg.flags & (TCP_SYN | TCP_FIN | TCP_RST) != 0
        {
            // Client connecting again or closing: whatever we had for that port is over.
            self.flows.remove(&seg.src_port);
        }
    }

    /// How often packets were lost and the tap had to resync.
    pub fn resyncs(&self) -> u64 {
        self.resyncs
    }

    /// Whether the tap is locked on to the stream of at least one connection.
    pub fn synced(&self) -> bool {
        self.flows.values().any(|f| f.synced)
    }
}

#[derive(Debug, Default)]
struct Flow {
    next_seq: Option<u32>,
    synced: bool,
    reader: FrameReader,
    /// While not synced: the data, and where each segment started in it.
    unsynced: Vec<u8>,
    starts: Vec<usize>,
    out_of_order: Vec<(u32, Vec<u8>)>,
    out_of_order_bytes: usize,
    lost: u64,
}

impl Flow {
    fn from_start(next_seq: u32) -> Self {
        Self {
            next_seq: Some(next_seq),
            synced: true,
            ..Self::default()
        }
    }

    fn accept(&mut self, seq: u32, data: &[u8], out: &mut Vec<Vec<u8>>) {
        if data.is_empty() {
            return;
        }
        let next = *self.next_seq.get_or_insert(seq);
        let diff = seq.wrapping_sub(next) as i32;
        if diff > 0 {
            // A gap: keep the segment until the missing data arrives.
            if self.out_of_order_bytes + data.len() > MAX_OUT_OF_ORDER
                || self.out_of_order.len() >= MAX_OUT_OF_ORDER_SEGMENTS
            {
                self.lose();
                self.accept(seq, data, out);
                return;
            }
            self.out_of_order_bytes += data.len();
            self.out_of_order.push((seq, data.to_vec()));
            return;
        }
        let skip = diff.unsigned_abs() as usize; // retransmitted bytes we already have
        if skip >= data.len() {
            return;
        }
        self.append(&data[skip..], out);

        // Segments that were waiting for this one.
        while let Some(i) = self
            .out_of_order
            .iter()
            .position(|(s, _)| s.wrapping_sub(self.next_seq.unwrap_or(*s)) as i32 <= 0)
        {
            let (s, d) = self.out_of_order.swap_remove(i);
            self.out_of_order_bytes -= d.len();
            let skip = self.next_seq.map_or(0, |n| n.wrapping_sub(s) as usize);
            if skip < d.len() {
                self.append(&d[skip..], out);
            }
        }
    }

    fn append(&mut self, data: &[u8], out: &mut Vec<Vec<u8>>) {
        self.next_seq = self.next_seq.map(|n| n.wrapping_add(data.len() as u32));
        if self.synced {
            self.reader.push(data);
            loop {
                match self.reader.next_frame() {
                    Ok(Some(frame)) => out.push(frame),
                    Ok(None) => return,
                    Err(_) => {
                        // Not a message boundary after all: look for one again.
                        self.synced = false;
                        self.reader = FrameReader::new();
                        self.lost += 1;
                        return;
                    }
                }
            }
        }
        self.starts.push(self.unsynced.len());
        self.unsynced.extend_from_slice(data);
        self.try_resync(out);
    }

    fn try_resync(&mut self, out: &mut Vec<Vec<u8>>) {
        let found = self
            .starts
            .iter()
            .copied()
            .find(|&s| chain(&self.unsynced[s..]) == Chain::Valid);
        if let Some(start) = found {
            self.synced = true;
            self.reader = FrameReader::new();
            self.reader.push(&self.unsynced[start..]);
            self.unsynced.clear();
            self.starts.clear();
            while let Ok(Some(frame)) = self.reader.next_frame() {
                out.push(frame);
            }
            return;
        }
        // Forget starts that can't be right, and old data if there's too much.
        let unsynced = &self.unsynced;
        self.starts
            .retain(|&s| chain(&unsynced[s..]) != Chain::Invalid);
        if self.unsynced.len() > MAX_UNSYNCED {
            let cut = self.unsynced.len() - MAX_UNSYNCED / 2;
            self.unsynced.drain(..cut);
            self.starts.retain(|&s| s >= cut);
            for s in &mut self.starts {
                *s -= cut;
            }
        }
    }

    /// Packets were lost: start over from the next segment.
    fn lose(&mut self) {
        *self = Self {
            lost: self.lost + 1,
            ..Self::default()
        };
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Chain {
    /// At least [`RESYNC_MIN_FRAMES`] plausible messages in a row.
    Valid,
    /// Plausible so far, but too short to tell.
    Undecided,
    Invalid,
}

fn chain(buf: &[u8]) -> Chain {
    let mut i = 0;
    let mut frames = 0;
    while let Some(head) = buf.get(i..i + 4) {
        let len = u32::from_le_bytes(head.try_into().unwrap()) as usize;
        if len == 0 || len > RESYNC_MAX_FRAME {
            return Chain::Invalid;
        }
        match buf.get(i + 4) {
            Some(&tag) if tag > MAX_TAG => return Chain::Invalid,
            Some(_) => {}
            None => break,
        }
        if buf.len() < i + 4 + len {
            break;
        }
        frames += 1;
        if frames >= RESYNC_MIN_FRAMES {
            return Chain::Valid;
        }
        i += 4 + len;
    }
    Chain::Undecided
}

#[cfg(test)]
mod tests {
    use super::*;

    const PORT: u16 = 6971;
    const CLIENT: u16 = 50000;

    /// A stream of PacketReceived-like messages, written as nineveh does: length, then payload.
    fn writes(n: usize) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
        let mut msgs = Vec::new();
        let mut segs = Vec::new();
        for i in 0..n {
            let payload: Vec<u8> = [4, 0x1a, 4, 0, 4]
                .into_iter()
                .chain((0..(i * 37 % 300) as u8).map(|b| b ^ 0x5a))
                .collect();
            segs.push((payload.len() as u32).to_le_bytes().to_vec());
            segs.push(payload.clone());
            msgs.push(payload);
        }
        (msgs, segs)
    }

    fn seg(seq: u32, payload: &[u8]) -> TcpSegment<'_> {
        TcpSegment {
            src_port: PORT,
            dst_port: CLIENT,
            seq,
            flags: 0,
            payload,
        }
    }

    /// Feeds segments starting at `first`, numbering sequence from `isn`.
    fn feed(tap: &mut Tap, segs: &[Vec<u8>], first: usize, isn: u32) -> Vec<Vec<u8>> {
        let mut seq = isn;
        for s in &segs[..first] {
            seq = seq.wrapping_add(s.len() as u32);
        }
        let mut out = Vec::new();
        for s in &segs[first..] {
            tap.push(&seg(seq, s), &mut out);
            seq = seq.wrapping_add(s.len() as u32);
        }
        out
    }

    #[test]
    fn from_connection_start() {
        let (msgs, segs) = writes(20);
        let mut tap = Tap::new(PORT);
        let mut out = Vec::new();
        let isn = 0xffff_ff00; // wraps around during the stream
        tap.push(
            &TcpSegment {
                flags: TCP_SYN,
                ..seg(isn, &[])
            },
            &mut out,
        );
        out.extend(feed(&mut tap, &segs, 0, isn.wrapping_add(1)));
        assert_eq!(out, msgs);
        assert!(tap.synced());
    }

    #[test]
    fn joins_mid_stream_at_length_or_payload_segment() {
        let (msgs, segs) = writes(30);
        for first in [7, 8, 9, 10] {
            let mut tap = Tap::new(PORT);
            let out = feed(&mut tap, &segs, first, 1000);
            // Starts at the first whole message from where the capture began.
            let skip = first.div_ceil(2);
            assert_eq!(out, msgs[skip..], "first segment {first}");
        }
    }

    #[test]
    fn coalesced_segments_still_work() {
        let (msgs, segs) = writes(30);
        let joined: Vec<Vec<u8>> = segs.chunks(3).map(|c| c.concat()).collect();
        let mut tap = Tap::new(PORT);
        let out = feed(&mut tap, &joined, 0, 1);
        // Segment 0 starts at message 0, so nothing is skipped.
        assert_eq!(out, msgs);
    }

    #[test]
    fn reorders_and_drops_retransmissions() {
        let (msgs, segs) = writes(10);
        let mut seqs = Vec::new();
        let mut seq = 5u32;
        for s in &segs {
            seqs.push(seq);
            seq += s.len() as u32;
        }
        let mut order: Vec<usize> = (0..segs.len()).collect();
        order.swap(3, 4);
        order.swap(10, 12);
        order.insert(6, 2); // retransmission
        let mut tap = Tap::new(PORT);
        let mut out = Vec::new();
        for i in order {
            tap.push(&seg(seqs[i], &segs[i]), &mut out);
        }
        assert_eq!(out, msgs);
        assert_eq!(tap.resyncs(), 0);
    }

    #[test]
    fn resyncs_after_lost_packets() {
        let (msgs, segs) = writes(200);
        let mut seqs = Vec::new();
        let mut seq = 1u32;
        for s in &segs {
            seqs.push(seq);
            seq += s.len() as u32;
        }
        let mut tap = Tap::new(PORT);
        let mut out = Vec::new();
        for (i, s) in segs.iter().enumerate() {
            if i == 41 {
                continue; // lost forever
            }
            tap.push(&seg(seqs[i], s), &mut out);
        }
        assert_eq!(tap.resyncs(), 1);
        // Everything before the loss, then everything from some point after it, in order.
        assert_eq!(out[..20], msgs[..20]);
        let resumed = msgs.iter().position(|m| *m == out[20]).unwrap();
        assert!(resumed > 20);
        assert_eq!(out[20..], msgs[resumed..]);
    }

    #[test]
    fn ignores_client_data_and_forgets_closed_connections() {
        let (_, segs) = writes(10);
        let mut tap = Tap::new(PORT);
        feed(&mut tap, &segs, 0, 1);
        assert!(tap.synced());
        let mut out = Vec::new();
        tap.push(
            &TcpSegment {
                src_port: CLIENT,
                dst_port: PORT,
                seq: 0,
                flags: TCP_FIN,
                payload: &[],
            },
            &mut out,
        );
        assert!(!tap.synced());
        assert!(out.is_empty());
    }

    #[test]
    fn random_bytes_never_lock_on() {
        let mut tap = Tap::new(PORT);
        let mut out = Vec::new();
        let mut x: u64 = 0x1234_5678_9abc_def0;
        let mut seq = 0u32;
        for _ in 0..2000 {
            let data: Vec<u8> = (0..64)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    x as u8
                })
                .collect();
            tap.push(&seg(seq, &data), &mut out);
            seq = seq.wrapping_add(64);
        }
        assert!(out.is_empty());
    }

    #[test]
    fn parses_loopback_frame() {
        // NULL header (AF_INET), IPv4 20 bytes, TCP 20 bytes, 3 payload bytes.
        let mut f = vec![2, 0, 0, 0];
        let mut ip = vec![
            0x45, 0, 0, 43, 0, 0, 0x40, 0, 128, 6, 0, 0, 127, 0, 0, 1, 127, 0, 0, 1,
        ];
        let mut tcp = vec![
            0x1b, 0x3b, 0xc3, 0x50, 0, 0, 0x10, 0, 0, 0, 0, 0, 0x50, 0x18, 0, 0, 0, 0, 0, 0,
        ];
        ip.append(&mut tcp);
        ip.extend_from_slice(&[9, 8, 7]);
        f.append(&mut ip);
        let s = parse_frame(0, &f).unwrap();
        assert_eq!(
            (s.src_port, s.dst_port, s.seq, s.flags),
            (6971, 50000, 0x1000, 0x18)
        );
        assert_eq!(s.payload, [9, 8, 7]);
        assert_eq!(parse_frame(147, &f), None);
    }
}
