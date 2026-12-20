//! A structured doc rebuilt from its live content alone (a purge of the whole history,
//! `session/live/purge/keys.rs`): a fresh Yrs state whose items are only what the doc shows now,
//! with new identities. Yrs keeps a deleted map key as an item that holds its name (garbage
//! collection takes its value, never its name), so a key once set stays in the state for good;
//! only a fresh state leaves it out.
//!
//! - **Registers as they are spelled.** Every map entry and every list register is copied with its
//!   write and its value (`<write>\x1f<value>`): the winners, the store's element rows and the
//!   change records still name the same writes. A list's slots go in their order, in one range.
//! - **Text** goes in whole, by the session's client.
//! - **The floor.** A write's id counts its client's clock and the doc's deleted units
//!   (`YrsDoc::change_number`), and a fresh state starts both over, so a later write could take an
//!   id an earlier write still holds. The rebuild first writes and deletes `floor` units under the
//!   empty key of one map (a nested text, deleted at once: garbage collection leaves only its
//!   count), so every later change number is past every earlier one.

use std::collections::{HashMap, HashSet};

use yrs::{Array, GetString, Map, MapRef, Out, ReadTxn, Text, TextPrelim, TextRef, TransactionMut};

use super::{malformed, ListRefs};
use crate::doc::DocError;

/// One doc's handles on its roots.
pub(crate) struct Roots<'a> {
    pub texts: &'a HashMap<&'static str, TextRef>,
    pub lists: &'a HashMap<&'static str, ListRefs>,
    pub maps: &'a HashMap<&'static str, MapRef>,
}

/// The floor for a doc whose state vector's highest clock is `top` and that has deleted `deleted`
/// units: past every change number it has given.
pub(crate) fn floor(top: u64, deleted: u64) -> u64 {
    top + deleted + 1
}

/// Fill `to` (a fresh doc's roots, in its transaction `t`) with `from`'s live content, read in
/// `old` (module docs), after the floor.
pub(crate) fn fill<T: ReadTxn>(
    old: &T,
    from: &Roots<'_>,
    t: &mut TransactionMut,
    to: &Roots<'_>,
    floor: u64,
) -> Result<(), DocError> {
    // the floor, under the empty key of the first map by name (a map root, or a list's position
    // register): no key the kit writes is empty
    let mut names: Vec<_> = to.maps.keys().copied().collect();
    names.sort_unstable();
    let pad = match names.first() {
        Some(n) => Some(&to.maps[n]),
        None => {
            let mut lists: Vec<_> = to.lists.keys().copied().collect();
            lists.sort_unstable();
            lists.first().map(|n| &to.lists[n].pos)
        }
    };
    if let Some(m) = pad {
        let units = usize::try_from(floor).map_err(|_| malformed("a floor past memory"))?;
        m.insert(t, "", TextPrelim::new("\0".repeat(units)));
        m.remove(t, "");
    }
    for (name, text) in from.texts {
        let s = text.get_string(old);
        if !s.is_empty() {
            to.texts[name].insert(t, 0, &s);
        }
    }
    for (name, m) in from.maps {
        copy_map(old, m, t, &to.maps[name])?;
    }
    for (name, l) in from.lists {
        let to = &to.lists[name];
        let mut slots = Vec::new();
        for o in l.slots.iter(old) {
            match o {
                Out::Any(a) => slots.push(a),
                _ => return Err(malformed(format!("a slot of {name:?} that is no value"))),
            }
        }
        if !slots.is_empty() {
            to.slots.insert_range(t, 0, slots);
        }
        copy_map(old, &l.pos, t, &to.pos)?;
        copy_map(old, &l.val, t, &to.val)?;
        copy_map(old, &l.dead, t, &to.dead)?;
    }
    Ok(())
}

/// Every live entry of `from` into `to`, as it is.
fn copy_map<T: ReadTxn>(
    old: &T,
    from: &MapRef,
    t: &mut TransactionMut,
    to: &MapRef,
) -> Result<(), DocError> {
    for (k, v) in from.iter(old) {
        match v {
            Out::Any(a) => {
                to.insert(t, k, a);
            }
            _ => return Err(malformed(format!("a map entry {k:?} that is no value"))),
        }
    }
    Ok(())
}

/// Whether `state` (Yjs v1, the wire encoding) holds any of `names` as a key: written there as its
/// length and its bytes, as every map entry's name is. A key of at most
/// [`crate::elem::MAX_MAP_KEY_LEN`] bytes has a length of one or two bytes.
pub(crate) fn holds_any_key(state: &[u8], names: &[&str]) -> bool {
    let set: HashSet<&[u8]> = names.iter().map(|n| n.as_bytes()).collect();
    let lens: HashSet<usize> = set.iter().map(|n| n.len()).collect();
    if set.is_empty() {
        return false;
    }
    for i in 0..state.len() {
        let b0 = state[i] as usize;
        let (len, used) = match (b0 & 0x80, state.get(i + 1)) {
            (0, _) => (b0, 1),
            (_, Some(&b1)) if b1 & 0x80 == 0 => ((b0 & 0x7f) | ((b1 as usize) << 7), 2),
            _ => continue,
        };
        if !lens.contains(&len) {
            continue;
        }
        let at = i + used;
        if state.get(at..at + len).is_some_and(|s| set.contains(s)) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::holds_any_key;

    fn varstring(s: &str) -> Vec<u8> {
        let mut out = Vec::new();
        let mut n = s.len();
        while n >= 0x80 {
            out.push((n as u8 & 0x7f) | 0x80);
            n >>= 7;
        }
        out.push(n as u8);
        out.extend_from_slice(s.as_bytes());
        out
    }

    /// A key is found as its length and its bytes, short or long; the same bytes without their
    /// length, or inside a longer string, are not a key.
    #[test]
    fn a_key_is_found_by_its_length_and_its_bytes() {
        let long = "k".repeat(200);
        for name in ["title", long.as_str()] {
            let mut b = vec![1, 2, 3];
            b.extend(varstring(name));
            b.push(9);
            assert!(holds_any_key(&b, &[name]), "row: found {}", name.len());
        }
        let inside = varstring("a title here");
        assert!(
            !holds_any_key(&inside, &["title"]),
            "row: not inside a longer string"
        );
        assert!(
            !holds_any_key(b"title", &["title"]),
            "row: not without its length"
        );
        assert!(
            !holds_any_key(&varstring("title"), &[]),
            "row: nothing asked"
        );
    }
}
