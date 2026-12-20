//! Minimal pcapng reader for replaying loopback captures of nineveh's IPC traffic.
//! Development and tests only (feature `replay`); the shipped app never reads captures.
//!
//! Supports what Wireshark/Npcap produce on Windows loopback: Section Header, Interface
//! Description and Enhanced Packet blocks, link types NULL/loopback (0), Ethernet (1) and raw
//! IPv4 (101/228). TCP parsing and stream reassembly are in [`crate::tap`], shared with the app.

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

#[derive(Clone, Copy)]
struct Iface {
    link_type: u16,
    /// Timestamp units per second.
    ts_per_sec: u64,
}

/// One captured frame.
pub struct Packet<'a> {
    pub link_type: u16,
    /// Nanoseconds since the epoch.
    pub ts_ns: u64,
    pub data: &'a [u8],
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

/// All captured frames, in file order.
pub fn packets(d: &[u8]) -> Result<Vec<Packet<'_>>, PcapError> {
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
