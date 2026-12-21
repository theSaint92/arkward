//! Which character logged in: its name, from the message the game sends on entering the world.
//!
//! That message holds the roster's owner number (the same as in the progress message) and exactly
//! one character name, written as a u16 LE length in characters followed by UTF-16LE. Other messages
//! with names either don't hold the owner number (chat, other players) or hold several names (the
//! character-select list). No fixed offsets: patches move fields around.

/// Longest name the game allows.
const MAX_NAME: usize = 16;
/// Bigger messages are never the world-entry one (observed: about 1.5 KB).
pub const MAX_MESSAGE: usize = 16 * 1024;

/// Every length-prefixed name in `payload`: first letter upper case, the rest lower case, 2 to 16
/// letters (Lost Ark's naming rule).
pub fn names(payload: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 2 <= payload.len() {
        let n = u16::from_le_bytes([payload[i], payload[i + 1]]) as usize;
        let end = i + 2 + 2 * n;
        if (2..=MAX_NAME).contains(&n) && end <= payload.len() {
            let units = payload[i + 2..end]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c));
            if let Ok(s) = char::decode_utf16(units).collect::<Result<String, _>>() {
                let mut cs = s.chars();
                let first = cs
                    .next()
                    .is_some_and(|c| c.is_alphabetic() && c.is_uppercase());
                if first && cs.all(|c| c.is_alphabetic() && c.is_lowercase()) {
                    out.push(s);
                    i = end;
                    continue;
                }
            }
        }
        i += 1;
    }
    out
}

/// The one name in a message, if it has exactly one.
pub fn single_name(payload: &[u8]) -> Option<String> {
    if payload.len() > MAX_MESSAGE {
        return None;
    }
    let mut n = names(payload);
    (n.len() == 1).then(|| n.remove(0))
}

/// Whether `payload` holds the owner number (u64 LE).
pub fn has_owner(payload: &[u8], owner: u64) -> bool {
    let o = owner.to_le_bytes();
    payload.windows(8).any(|w| w == o)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(s: &str) -> Vec<u8> {
        let units: Vec<u16> = s.encode_utf16().collect();
        let mut v = (units.len() as u16).to_le_bytes().to_vec();
        for u in units {
            v.extend_from_slice(&u.to_le_bytes());
        }
        v
    }

    #[test]
    fn finds_length_prefixed_names_only() {
        let mut p = vec![4, 0, 9, 9];
        p.extend(name("Mokokoseed"));
        p.extend([0, 1, 2]);
        p.extend(name("notaname"));
        p.extend(name("ALLCAPS"));
        assert_eq!(names(&p), vec!["Mokokoseed".to_string()]);
        assert_eq!(single_name(&p), Some("Mokokoseed".into()));
        p.extend(name("Secondone"));
        assert_eq!(single_name(&p), None);
    }

    #[test]
    fn owner_anywhere() {
        let mut p = vec![1, 2, 3];
        p.extend(0x0102_0304_0506_0708u64.to_le_bytes());
        assert!(has_owner(&p, 0x0102_0304_0506_0708));
        assert!(!has_owner(&p, 7));
    }
}
