//! Docs by their path. A doc's place is its row in `paths` (`{space}\0{path}` -> its id), written
//! with the doc and moved with its key, so what is asked here reads no doc's own row: a doc whose
//! row is damaged is listed like any other, and nothing is loaded.
//!
//! **Under a path, by whole parts.** The docs below `a/b` are the keys from `a/b/` up to `a/b0`
//! (`0` comes right after `/`), so `a/bc` and `a/b-x` are never read, not read and left out. The
//! doc AT `a/b` is a look of its own: in key order `a/b-x` stands between it and `a/b/c`.
//!
//! Plants (`MPC_BETA_PLANT`): `keys-under-reads-the-rest` (every key from there on read and left
//! out), `keys-page-repeats-its-end` (a page starts with the last one's end).

use std::ops::Bound;

use redb::ReadableTable;

use super::WriteAs;
use super::{
    dec_meta, enc_meta, AsideRow, DocId, DocKey, DocStore, HostOp, SetAside, StoreError, DOCS,
    PATHS,
};

/// Why a doc that stood in a move's way is set aside ([`SetAside::what`]): the caller's word, not
/// damage.
pub(crate) const MOVED_OVER: &str = "replaced by a move";

#[cfg(test)]
thread_local! {
    /// Run once a move's keys are committed (a row that stops the process there).
    pub(crate) static AFTER_MOVE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn after_move() {
    let f = AFTER_MOVE.with(|f| f.borrow_mut().take());
    if let Some(f) = f {
        f();
    }
}

/// Where the kit puts docs set aside, in each space: U+0001 is in no path a workspace gives.
pub(crate) const ASIDE: &str = "\u{1}aside/";
/// Right after every path of [`ASIDE`].
const ASIDE_END: &str = "\u{1}aside0";

/// Returned by [`DocStore::keys_under`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct KeysPage {
    /// The keys: the doc at the path first, then those below it, by their path's bytes.
    pub keys: Vec<DocKey>,
    /// What to pass as `after` for the next page; `None`: there is no more.
    pub next: Option<String>,
}

#[cfg(test)]
thread_local! {
    /// The rows of `paths` this thread's [`DocStore::keys_under`] calls read.
    pub(crate) static ROWS_READ: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn row_read() {
    #[cfg(test)]
    ROWS_READ.with(|n| n.set(n.get() + 1));
}

/// What a move of docs' keys would meet ([`DocStore::move_look`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct MoveLook {
    /// Each doc that moves: its id, its key and its key after.
    pub docs: Vec<(DocId, DocKey, DocKey)>,
    /// The keys there that another doc has, the first [`TAKEN_NAMED`], and how many there are.
    pub taken: Vec<DocKey>,
    pub taken_count: u64,
    /// Of the docs that move, those whose own row doesn't decode, by their key now.
    pub unreadable: Vec<DocKey>,
}

/// The most taken keys a move names.
pub(crate) const TAKEN_NAMED: usize = 100;

/// Which docs a move takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    /// Those at the path and below it.
    Under,
    /// The one at the path.
    One,
}

fn look_in(
    paths: &impl ReadableTable<&'static str, u64>,
    docs: &impl ReadableTable<u64, &'static [u8]>,
    space: &str,
    (from, to): (&str, &str),
    scope: Scope,
) -> Result<MoveLook, StoreError> {
    let at = |p: &str| DocKey {
        space: space.to_owned(),
        path: p.to_owned(),
    };
    let mut out = MoveLook::default();
    if let Some(id) = paths.get(at(from).index().as_str())? {
        out.docs.push((id.value(), at(from), at(to)));
    }
    if scope == Scope::Under {
        let (first, end) = (
            at(&format!("{from}/")).index(),
            at(&format!("{from}0")).index(),
        );
        let front = at("").index().len();
        for kv in paths.range(first.as_str()..end.as_str())? {
            let (k, id) = kv?;
            let path = &k.value()[front..];
            if !path.contains('\u{0}') {
                let new = format!("{to}{}", &path[from.len()..]);
                out.docs.push((id.value(), at(path), at(&new)));
            }
        }
    }
    let moving: std::collections::HashSet<DocId> = out.docs.iter().map(|(id, ..)| *id).collect();
    for (id, old, new) in &out.docs {
        let there = paths.get(new.index().as_str())?.map(|v| v.value());
        if there.is_some_and(|x| !moving.contains(&x)) {
            out.taken_count += 1;
            if out.taken.len() < TAKEN_NAMED {
                out.taken.push(new.clone());
            }
        }
        let readable = docs.get(*id)?.map(|m| dec_meta(m.value()).is_ok());
        if readable != Some(true) {
            out.unreadable.push(old.clone());
        }
    }
    Ok(out)
}

/// What [`DocStore::move_docs`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MovedDocs {
    Moved {
        look: MoveLook,
        aside: Vec<SetAside>,
    },
    /// Nothing moved, no host operation is done.
    Taken { keys: Vec<DocKey>, count: u64 },
}

impl DocStore {
    /// What moving `from` to `to` in `space` would meet, from one consistent read.
    pub(crate) fn move_look(
        &self,
        space: &str,
        from_to: (&str, &str),
        scope: Scope,
    ) -> Result<MoveLook, StoreError> {
        let r = self.begin_read()?;
        let (paths, docs) = (r.open_table(PATHS)?, r.open_table(DOCS)?);
        look_in(&paths, &docs, space, from_to, scope)
    }

    /// Move the keys of the docs at `from` (and below it, by `scope`) to the same place at `to`, with
    /// the host's own `ops`, in **one** transaction that waits for the disk: all or none. A doc at
    /// one of the new places that `aside_first` names is set aside in it, at `now`; any other there
    /// refuses the move. A doc whose own row doesn't decode moves like the others: its place is its
    /// row in `paths`. Copies set aside follow their file.
    pub(crate) fn move_docs(
        &self,
        space: &str,
        from_to: (&str, &str),
        scope: Scope,
        ops: &[HostOp<'_>],
        aside_first: &[DocKey],
        now: u64,
    ) -> Result<MovedDocs, StoreError> {
        // what a doc set aside never gave its file is asked before the transaction
        let mut asides = Vec::new();
        for key in aside_first {
            if let Some(id) = self.find(key)? {
                asides.push((id, key.clone(), self.unsaved_changes(id)));
            }
        }
        let w = self.begin_write(WriteAs::Kit)?;
        let mut aside = Vec::new();
        for (id, was, unsaved) in asides {
            let row = AsideRow {
                was,
                at_ms: now,
                what: MOVED_OVER.to_owned(),
                unsaved,
            };
            aside.push(Self::move_aside_in(&w, id, row)?);
        }
        let look = {
            let (paths, docs) = (w.open_table(PATHS)?, w.open_table(DOCS)?);
            look_in(&paths, &docs, space, from_to, scope)?
        };
        if look.taken_count > 0 {
            return Ok(MovedDocs::Taken {
                keys: look.taken,
                count: look.taken_count,
            });
        }
        {
            let mut paths = w.open_table(PATHS)?;
            let mut docs = w.open_table(DOCS)?;
            // every old place first: a new one may be another moving doc's old one
            for (_, old, _) in &look.docs {
                paths.remove(old.index().as_str())?;
            }
            for (id, _, new) in &look.docs {
                paths.insert(new.index().as_str(), id)?;
                let meta = docs.get(id)?.map(|m| dec_meta(m.value()));
                if let Some(Ok(mut meta)) = meta {
                    meta.key = new.clone();
                    docs.insert(id, enc_meta(&meta).as_slice())?;
                }
            }
        }
        Self::follow_move_in(&w, space, from_to, scope)?;
        // the plant: the host's operations in a transaction of their own, after the move's
        if crate::beta_plant::planted("move-leaves-the-hosts-ops-behind") {
            w.commit()?;
            #[cfg(test)]
            after_move();
            self.host_ops(self.begin_write(WriteAs::Kit)?, ops)?;
            return Ok(MovedDocs::Moved { look, aside });
        }
        self.host_ops(w, ops)?;
        #[cfg(test)]
        after_move();
        Ok(MovedDocs::Moved { look, aside })
    }

    /// The keys of every doc of `space` at `path` or below it, in pages of at most `limit` (at
    /// least 1): the first page with `after` `None`, each next one with the last page's
    /// [`KeysPage::next`]. By whole parts: `a/b` has `a/b` and `a/b/c`, never `a/bc`. `path` is as
    /// the host gives its keys' paths, `/` between parts, nothing resolved or folded; a `/` at its
    /// end says the same, and an empty one is the whole space. Nothing is loaded and no doc's own
    /// row is read, so one that can't be opened is listed too; docs the kit set aside are not.
    ///
    /// Each page is one consistent read. A doc made, moved or deleted between two pages is in the
    /// rest or isn't; every doc that stays where it is comes once.
    pub fn keys_under(
        &self,
        space: &str,
        path: &str,
        after: Option<&str>,
        limit: usize,
    ) -> Result<KeysPage, StoreError> {
        let limit = limit.max(1);
        let path = path.strip_suffix('/').unwrap_or(path);
        let at = |p: &str| format!("{space}\u{0}{p}");
        let r = self.begin_read()?;
        let t = r.open_table(PATHS)?;
        let mut page = KeysPage::default();
        let key = |path: &str| DocKey {
            space: space.to_owned(),
            path: path.to_owned(),
        };
        if after.is_none() {
            row_read();
            if t.get(at(path).as_str())?.is_some() {
                page.keys.push(key(path));
            }
        }
        // below it; the whole space's in two, around the docs set aside
        let below = match path {
            "" => vec![
                (at(""), at(ASIDE)),
                (at(ASIDE_END), format!("{space}\u{1}")),
            ],
            p => vec![(at(&format!("{p}/")), at(&format!("{p}0")))],
        };
        let front = at("").len();
        for (from, to) in below {
            let from = match after.map(at) {
                // the plant: a page starts with the last one's end
                Some(a) if a >= from && crate::beta_plant::planted("keys-page-repeats-its-end") => {
                    Bound::Included(a)
                }
                Some(a) if a >= from => Bound::Excluded(a),
                // (the doc at an empty path is the first one, above)
                _ if path.is_empty() && from == at("") => Bound::Excluded(from),
                _ => Bound::Included(from),
            };
            if matches!(&from, Bound::Included(a) | Bound::Excluded(a) if *a >= to) {
                continue;
            }
            // the plant: every key from there on looked at, and those not under the path left out
            let wide = crate::beta_plant::planted("keys-under-reads-the-rest");
            let end = match wide {
                true => Bound::Unbounded,
                false => Bound::Excluded(to.as_str()),
            };
            let from = from.as_ref().map(String::as_str);
            for kv in t.range::<&str>((from, end))? {
                row_read();
                let k = kv?.0;
                let k = k.value();
                if wide && k >= to.as_str() {
                    continue;
                }
                let rest = &k[front..];
                // another space's, whose name goes on with a NUL where this one's ends
                if rest.contains('\u{0}') {
                    continue;
                }
                if page.keys.len() == limit {
                    page.next = page.keys.last().map(|k| k.path.clone());
                    return Ok(page);
                }
                page.keys.push(key(rest));
            }
        }
        Ok(page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::DOCS;

    struct Fx(std::path::PathBuf, DocStore);
    impl Drop for Fx {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn fx(tag: &str, keys: &[(&str, &str)]) -> Fx {
        let d = std::env::temp_dir().join(format!("k2mb-by-path-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let s = DocStore::open(d.join("docs.redb")).unwrap();
        for (space, path) in keys {
            add(&s, space, path);
        }
        Fx(d, s)
    }

    fn key(space: &str, path: &str) -> DocKey {
        DocKey {
            space: space.into(),
            path: path.into(),
        }
    }

    fn add(s: &DocStore, space: &str, path: &str) -> u64 {
        let mut m = crate::store::tests::meta(path);
        m.key = key(space, path);
        s.create(&m).unwrap()
    }

    /// Every page of `limit`, joined; each but the last is full.
    fn all(s: &DocStore, space: &str, path: &str, limit: usize) -> Vec<String> {
        let (mut out, mut after) = (Vec::new(), None::<String>);
        loop {
            let p = s.keys_under(space, path, after.as_deref(), limit).unwrap();
            assert!(p.keys.iter().all(|k| k.space == space), "row: {p:?}");
            assert!(p.keys.len() <= limit, "row: at most {limit}: {p:?}");
            out.extend(p.keys.into_iter().map(|k| k.path));
            match p.next {
                Some(n) => {
                    assert_eq!(out.last(), Some(&n), "row: the next page goes on after it");
                    after = Some(n);
                }
                None => return out,
            }
            assert!(out.len() < 100, "row: the pages of {limit} end: {out:?}");
        }
    }

    const WS: &[(&str, &str)] = &[
        ("ws", "a"),
        ("ws", "a/b"),
        ("ws", "a/b-x"),
        ("ws", "a/b.md"),
        ("ws", "a/b/c"),
        ("ws", "a/b/c/d.md"),
        ("ws", "a/b/é.md"),
        ("ws", "a/bc"),
        ("ws", "a/bc/x"),
        ("ws", "\u{1}foo"),
        ("ws", "A/b/c"),
        ("ws2", "a/b/other"),
        ("w", "a/b/other"),
        ("ws\u{0}a/b", "c"),
        ("ws", "\u{1}aside/00000000000000000007"),
    ];

    /// Whole parts, every page size, spaces whose names are alike, and no doc set aside.
    #[test]
    fn the_keys_under_a_path_are_its_own_and_those_below_it() {
        let f = fx("parts", WS);
        for limit in [1, 2, 3, 50] {
            let under = |p: &str| all(&f.1, "ws", p, limit);
            let b = ["a/b", "a/b/c", "a/b/c/d.md", "a/b/é.md"];
            assert_eq!(under("a/b"), b, "row: pages of {limit}");
            assert_eq!(under("a/b/"), b, "row: a / at the end says the same");
            assert_eq!(under("a/b/c/d.md"), ["a/b/c/d.md"], "row: one file");
            assert_eq!(under("a/b/é.md"), ["a/b/é.md"], "row: one file");
            assert_eq!(under("b"), [""; 0], "row: nothing there");
            assert_eq!(under("a/bc"), ["a/bc", "a/bc/x"], "row: pages of {limit}");
            let mut whole: Vec<&str> = WS
                .iter()
                .filter(|(s, p)| *s == "ws" && !p.starts_with(ASIDE))
                .map(|(_, p)| *p)
                .collect();
            whole.sort_unstable();
            assert_eq!(under(""), whole, "row: the whole space, none set aside");
        }
        assert_eq!(all(&f.1, "ws2", "a", 9), ["a/b/other"]);
        assert_eq!(all(&f.1, "none", "", 9), [""; 0]);
    }

    /// A doc made, moved or deleted between two pages: the ones that stay come once each.
    #[test]
    fn a_change_between_two_pages_loses_and_repeats_none_of_the_others() {
        let f = fx("between", WS);
        let s = &f.1;
        let first = s.keys_under("ws", "a/b", None, 2).unwrap();
        assert_eq!(first.next.as_deref(), Some("a/b/c"));
        let id = s.find(&key("ws", "a/b/c")).unwrap().unwrap();
        s.delete_doc(id, 1).unwrap();
        add(s, "ws", "a/b/a-new");
        let id = s.find(&key("ws", "a/bc")).unwrap().unwrap();
        s.rekey(id, key("ws", "a/b/d")).unwrap();
        let rest = s.keys_under("ws", "a/b", first.next.as_deref(), 9).unwrap();
        let paths: Vec<&str> = rest.keys.iter().map(|k| k.path.as_str()).collect();
        assert_eq!(paths, ["a/b/c/d.md", "a/b/d", "a/b/é.md"]);
        assert_eq!(rest.next, None);
    }

    /// A doc whose own row is damaged, or gone, is listed: the row isn't read.
    #[test]
    fn a_doc_with_a_damaged_row_is_listed() {
        let f = fx("damaged", WS);
        let id = f.1.find(&key("ws", "a/b/c")).unwrap().unwrap();
        let w = f.1.begin_write(crate::store::KIT).unwrap();
        let junk: &[u8] = &[0xff, 0xff];
        w.open_table(DOCS).unwrap().insert(id, junk).unwrap();
        w.commit().unwrap();
        assert!(f.1.meta(id).is_err(), "control: its row doesn't read");
        assert!(all(&f.1, "ws", "a/b", 9).contains(&"a/b/c".to_owned()));
    }

    /// What is read: the docs under the path and one look at the path itself, with 10,000 others
    /// beside them, before them and after them.
    #[test]
    fn only_the_rows_under_the_path_are_read() {
        let f = fx("read", WS);
        let w = f.1.begin_write(crate::store::KIT).unwrap();
        {
            let mut t = w.open_table(PATHS).unwrap();
            for i in 0..5_000u64 {
                let (low, high) = (format!("ws\0a/a/{i}"), format!("ws\0z/{i}"));
                t.insert(low.as_str(), 100_000 + i).unwrap();
                t.insert(high.as_str(), 200_000 + i).unwrap();
            }
        }
        w.commit().unwrap();
        ROWS_READ.with(|n| n.set(0));
        let p = f.1.keys_under("ws", "a/b", None, 100).unwrap();
        assert_eq!(p.keys.len(), 4, "control: {p:?}");
        let read = ROWS_READ.with(std::cell::Cell::get);
        assert_eq!(
            read, 4,
            "row: one look and the three below it, no other row"
        );
    }
}
