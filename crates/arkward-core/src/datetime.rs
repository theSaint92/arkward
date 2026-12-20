//! The game's packed date-time format (6 bytes).
//!
//! ```text
//! u16 LE: year (low 12 bits) | month (high 4 bits)
//! u32 LE: day (5 bits) | hour (5) | minute (6) | second (6) | millisecond (10), lowest bits first
//! ```
//!
//! The time zone is not known yet, so values are kept as the game sends them.

use serde::{Deserialize, Serialize};
use std::fmt;

/// Earliest year accepted as a real completion date (the game launched in Korea in 2018).
pub const MIN_YEAR: u16 = 2018;
/// Latest year accepted; anything later is treated as garbage, not a date.
pub const MAX_YEAR: u16 = 2100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct GameDateTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub millisecond: u16,
}

impl GameDateTime {
    /// Size of the packed form in bytes.
    pub const PACKED_LEN: usize = 6;

    /// Decodes and validates a packed date. Returns `None` for anything that is not a valid
    /// date, which is what lets the detector reject random bytes.
    pub fn decode(b: &[u8]) -> Option<Self> {
        if b.len() < Self::PACKED_LEN {
            return None;
        }
        let ym = u16::from_le_bytes([b[0], b[1]]);
        let rest = u32::from_le_bytes([b[2], b[3], b[4], b[5]]);
        let dt = Self {
            year: ym & 0x0FFF,
            month: (ym >> 12) as u8,
            day: (rest & 0x1F) as u8,
            hour: ((rest >> 5) & 0x1F) as u8,
            minute: ((rest >> 10) & 0x3F) as u8,
            second: ((rest >> 16) & 0x3F) as u8,
            millisecond: (rest >> 22) as u16,
        };
        dt.is_valid().then_some(dt)
    }

    /// Packs the date back into the game's format (used by tests and fixture builders).
    pub fn encode(&self) -> [u8; Self::PACKED_LEN] {
        let ym = (self.year & 0x0FFF) | (u16::from(self.month) << 12);
        let rest = u32::from(self.day)
            | u32::from(self.hour) << 5
            | u32::from(self.minute) << 10
            | u32::from(self.second) << 16
            | u32::from(self.millisecond) << 22;
        let [a, b] = ym.to_le_bytes();
        let [c, d, e, f] = rest.to_le_bytes();
        [a, b, c, d, e, f]
    }

    pub fn is_valid(&self) -> bool {
        (MIN_YEAR..=MAX_YEAR).contains(&self.year)
            && (1..=12).contains(&self.month)
            && (1..=days_in_month(self.year, self.month)).contains(&self.day)
            && self.hour < 24
            && self.minute < 60
            && self.second < 60
            && self.millisecond < 1000
    }
}

fn days_in_month(year: u16, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400) => {
            29
        }
        2 => 28,
        _ => 0,
    }
}

impl fmt::Display for GameDateTime {
    /// ISO-8601 without a time zone, e.g. `2026-03-31T14:51:58.000`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}",
            self.year, self.month, self.day, self.hour, self.minute, self.second, self.millisecond
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dt(
        year: u16,
        month: u8,
        day: u8,
        hour: u8,
        minute: u8,
        second: u8,
        ms: u16,
    ) -> GameDateTime {
        GameDateTime {
            year,
            month,
            day,
            hour,
            minute,
            second,
            millisecond: ms,
        }
    }

    #[test]
    fn decodes_known_bytes() {
        // A real record from a capture: completed 2022-08-22 19:43:26.690.
        let b = [0xe6, 0x87, 0x76, 0xae, 0x9a, 0xac];
        assert_eq!(
            GameDateTime::decode(&b),
            Some(dt(2022, 8, 22, 19, 43, 26, 690))
        );
    }

    #[test]
    fn round_trips() {
        for d in [
            dt(2018, 1, 1, 0, 0, 0, 0),
            dt(2026, 12, 31, 23, 59, 59, 999),
            dt(2024, 2, 29, 12, 30, 1, 5),
        ] {
            assert_eq!(GameDateTime::decode(&d.encode()), Some(d));
        }
    }

    #[test]
    fn rejects_invalid_dates() {
        assert_eq!(GameDateTime::decode(&[0; 6]), None);
        assert_eq!(
            GameDateTime::decode(&dt(2025, 2, 29, 0, 0, 0, 0).encode()),
            None
        ); // not a leap year
        assert_eq!(
            GameDateTime::decode(&dt(2017, 5, 1, 0, 0, 0, 0).encode()),
            None
        );
        assert_eq!(GameDateTime::decode(&[0xff; 6]), None);
        assert_eq!(GameDateTime::decode(&[0xe6, 0x87]), None); // too short
    }

    #[test]
    fn displays_iso() {
        assert_eq!(
            dt(2026, 3, 31, 14, 51, 58, 7).to_string(),
            "2026-03-31T14:51:58.007"
        );
    }
}
