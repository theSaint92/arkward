//! Which character logged in: its name, from the message the game sends on entering the world.
//!
//! That message holds the roster's owner number (the same as in the progress message) and exactly
//! one character name, written as a u16 LE length in characters followed by UTF-16LE. Other messages
//! with names either don't hold the owner number (chat, other players) or hold several names (the
//! character-select list). No fixed offsets: patches move fields around.
//!
//! The roster's whole character list comes from the character-select messages: each holds
//! several names, one per character record, and every record holds the owner number. So between
//! any two neighbouring names there is the owner number. Messages that merely mention a few
//! names (settings, chat) fail that test. Confirmed on two captures of a 15-character roster,
//! before and after the 2026-12-16 patch moved the owner within the record.
//!
//! Some other messages pass it too (Power Pass characters, a list repeating one name, one with
//! the stronghold's name). What sets the character records apart is their size: each carries the
//! character's gear, 650 to 870 bytes apart in both captures, against 72 to 190 for the others.
//! So names must lie at least [`MIN_RECORD`] bytes apart, and none may repeat. The game sends the
//! list only on the character-select screen after choosing a server, not on a character swap.

/// Longest name the game allows.
const MAX_NAME: usize = 16;
/// Smallest distance between two names of the character-select list (observed: 658 to 868).
const MIN_RECORD: usize = 400;
/// Bigger messages are never the world-entry one (observed: about 1.5 KB).
pub const MAX_MESSAGE: usize = 16 * 1024;

/// Every length-prefixed name in `payload`: first letter upper case, the rest lower case, 2 to 16
/// letters (Lost Ark's naming rule).
pub fn names(payload: &[u8]) -> Vec<String> {
    names_at(payload).into_iter().map(|(_, s)| s).collect()
}

/// Like [`names`], with the byte range each name (length prefix included) takes.
fn names_at(payload: &[u8]) -> Vec<(std::ops::Range<usize>, String)> {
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
                    out.push((i..end, s));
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

/// The characters of a character-list message of this roster: at least two different names, at
/// least [`MIN_RECORD`] bytes apart, with the owner number between every two neighbouring ones.
/// `None` for any other message.
pub fn roster_names(payload: &[u8], owner: u64) -> Option<Vec<String>> {
    if payload.len() > MAX_MESSAGE {
        return None;
    }
    let found = names_at(payload);
    if found.len() < 2 {
        return None;
    }
    let records = found.windows(2).all(|w| {
        w[1].0.start - w[0].0.start >= MIN_RECORD
            && has_owner(&payload[w[0].0.end..w[1].0.start], owner)
    });
    let distinct = found
        .iter()
        .enumerate()
        .all(|(i, a)| found[..i].iter().all(|b| b.1 != a.1));
    (records && distinct).then(|| found.into_iter().map(|(_, s)| s).collect())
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
    fn roster_list_needs_the_owner_between_names() {
        let owner = 0x1122_3344_5566_7788u64;
        let rec = |n: &str| [&name(n)[..], &[0; 300], &owner.to_le_bytes(), &[0; 300]].concat();
        let list = [vec![4u8, 0], rec("Alpha"), rec("Bravo"), rec("Charlie")].concat();
        assert_eq!(
            roster_names(&list, owner),
            Some(vec!["Alpha".into(), "Bravo".into(), "Charlie".into()])
        );
        // Two names side by side (a settings message): not a character list.
        let settings = [vec![4u8], name("Enabled"), name("Client"), rec("Alpha")].concat();
        assert_eq!(roster_names(&settings, owner), None);
        // Another roster's list.
        assert_eq!(roster_names(&list, 7), None);
        // Small records (Power Pass characters and the like): not the character list.
        let small = |n: &str| [&name(n)[..], &[0; 50], &owner.to_le_bytes(), &[0; 50]].concat();
        let pass = [vec![4u8, 0], small("Alpha"), small("Bravo")].concat();
        assert_eq!(roster_names(&pass, owner), None);
        // A name repeated: not the character list either.
        let repeated = [vec![4u8, 0], rec("Alpha"), rec("Alpha"), rec("Bravo")].concat();
        assert_eq!(roster_names(&repeated, owner), None);
    }

    #[test]
    fn owner_anywhere() {
        let mut p = vec![1, 2, 3];
        p.extend(0x0102_0304_0506_0708u64.to_le_bytes());
        assert!(has_owner(&p, 0x0102_0304_0506_0708));
        assert!(!has_owner(&p, 7));
    }
}
