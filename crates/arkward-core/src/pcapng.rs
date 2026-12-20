//! Minimal pcapng reader for replaying loopback captures of nineveh's IPC traffic.
//! Development and tests only (feature `replay`); the shipped app never reads captures.
//!
//! Supports what Wireshark/Npcap produce on Windows loopback: Section Header, Interface
//! Description and Enhanced Packet blocks, link types NULL/loopback (0), Ethernet (1) and raw
//! IPv4 (101/228), IPv4 + TCP. One direction of one TCP port is reassembled by sequence number.

use std::collections::BTreeMap;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PcapError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("not a pcapng file")]
    NotPcapng,
    #[error("truncated or corrupt block at offset {0}")]
    Corrupt(usize),
}

/// A stretch of stream data and when (nanoseconds since the epoch) its first segment was captured.
#[derive(Debug, Clone)]
pub struct StreamChunk {
    pub ts_ns: u64,
    pub data: Vec<u8>,
}

#[derive(Clone, Copy)]
struct Iface {
    link_type: u16,
    /// Timestamp units per second.
    ts_per_sec: u64,
}

/// Reassembles the TCP payload sent *from* `src_port` (e.g. nineveh's 6971 → the client).
pub fn read_stream_from_port(bytes: &[u8], src_port: u16) -> Result<Vec<StreamChunk>, PcapError> {
    let mut segments: BTreeMap<u32, (u64, Vec<u8>)> = BTreeMap::new();
    for pkt in packets(bytes)? {
        if let Some((sport, seq, payload)) = tcp_segment(pkt.link_type, pkt.data) {
            if sport == src_port && !payload.is_empty() {
                segments.entry(seq).or_insert((pkt.ts_ns, payload.to_vec()));
            }
        }
    }
    // Merge overlapping/retransmitted segments into one ordered stream.
    // (Sequence-number wrap-around is ignored: fine for short captures.)
    let mut out: Vec<StreamChunk> = Vec::new();
    let mut next_seq: Option<u32> = None;
    for (seq, (ts_ns, data)) in segments {
        let skip = match next_seq {
            Some(n) if seq < n => (n - seq) as usize,
            _ => 0,
        };
        if skip >= data.len() {
            continue;
        }
        next_seq = Some(seq + data.len() as u32);
        out.push(StreamChunk {
            ts_ns,
            data: data[skip..].to_vec(),
        });
    }
    Ok(out)
}

struct Packet<'a> {
    link_type: u16,
    ts_ns: u64,
    data: &'a [u8],
}

fn rd16(b: &[u8], at: usize, le: bool) -> Option<u16> {
    let x: [u8; 2] = b.get(at..at + 2)?.try_into().ok()?;
    Some(if le {
        u16::from_le_bytes(x)
    } else {
        u16::from_be_bytes(x)
    })
}

fn rd32(b: &[u8], at: usize, le: bool) -> Option<u32> {
    let x: [u8; 4] = b.get(at..at + 4)?.try_into().ok()?;
    Some(if le {
        u32::from_le_bytes(x)
    } else {
        u32::from_be_bytes(x)
    })
}

fn packets(d: &[u8]) -> Result<Vec<Packet<'_>>, PcapError> {
    if d.len() < 12 || d[0..4] != [0x0A, 0x0D, 0x0D, 0x0A] {
        return Err(PcapError::NotPcapng);
    }
    let mut out = Vec::new();
    let mut ifaces: Vec<Iface> = Vec::new();
    let mut le = true;
    let mut i = 0;
    while i + 12 <= d.len() {
        let corrupt = || PcapError::Corrupt(i);
        if d[i..i + 4] == [0x0A, 0x0D, 0x0D, 0x0A] {
            // Section header: the byte-order magic decides endianness for this section.
            le = d.get(i + 8..i + 12).ok_or_else(corrupt)? == [0x4D, 0x3C, 0x2B, 0x1A];
            ifaces.clear();
        }
        let block_type = rd32(d, i, le).ok_or_else(corrupt)?;
        let block_len = rd32(d, i + 4, le).ok_or_else(corrupt)? as usize;
        if block_len < 12 || i + block_len > d.len() {
            return Err(corrupt());
        }
        let body = &d[i + 8..i + block_len - 4];
        match block_type {
            1 => {
                // Interface description: link type, then options (if_tsresol = code 9).
                let link_type = rd16(body, 0, le).ok_or_else(corrupt)?;
                let mut ts_per_sec = 1_000_000; // default: microseconds
                let mut o = 8;
                while let (Some(code), Some(len)) = (rd16(body, o, le), rd16(body, o + 2, le)) {
                    if code == 0 {
                        break;
                    }
                    let len = usize::from(len);
                    if code == 9 && len >= 1 {
                        if let Some(&r) = body.get(o + 4) {
                            ts_per_sec = if r & 0x80 == 0 {
                                10u64.saturating_pow(u32::from(r))
                            } else {
                                1u64.checked_shl(u32::from(r & 0x7F)).unwrap_or(1)
                            };
                        }
                    }
                    o += 4 + len.div_ceil(4) * 4;
                }
                ifaces.push(Iface {
                    link_type,
                    ts_per_sec,
                });
            }
            6 => {
                // Enhanced packet.
                let iface_id = rd32(body, 0, le).ok_or_else(corrupt)? as usize;
                let hi = u64::from(rd32(body, 4, le).ok_or_else(corrupt)?);
                let lo = u64::from(rd32(body, 8, le).ok_or_else(corrupt)?);
                let cap_len = rd32(body, 12, le).ok_or_else(corrupt)? as usize;
                let data = body.get(20..20 + cap_len).ok_or_else(corrupt)?;
                if let Some(iface) = ifaces.get(iface_id) {
                    let ts = (hi << 32) | lo;
                    let ts_ns = (u128::from(ts) * 1_000_000_000
                        / u128::from(iface.ts_per_sec.max(1)))
                        as u64;
                    out.push(Packet {
                        link_type: iface.link_type,
                        ts_ns,
                        data,
                    });
                }
            }
            _ => {}
        }
        i += block_len;
    }
    Ok(out)
}

/// Returns (source port, sequence number, payload) for IPv4 TCP packets.
fn tcp_segment(link_type: u16, pkt: &[u8]) -> Option<(u16, u32, &[u8])> {
    let ip = match link_type {
        0 => pkt.get(4..)?, // NULL/loopback: 4-byte address family
        1 => {
            if pkt.get(12..14)? != [0x08, 0x00] {
                return None;
            }
            pkt.get(14..)?
        }
        101 | 228 => pkt,
        _ => return None,
    };
    if ip.first()? >> 4 != 4 || *ip.get(9)? != 6 {
        return None;
    }
    let ihl = usize::from(ip[0] & 0x0F) * 4;
    let total = usize::from(u16::from_be_bytes([*ip.get(2)?, *ip.get(3)?]));
    let tcp = ip.get(ihl..total.min(ip.len()))?;
    let sport = u16::from_be_bytes([*tcp.first()?, *tcp.get(1)?]);
    let seq = u32::from_be_bytes(tcp.get(4..8)?.try_into().ok()?);
    let off = usize::from(tcp.get(12)? >> 4) * 4;
    Some((sport, seq, tcp.get(off..)?))
}
