//! Who wrote each part of a version, taken from the live doc when the version is cut and kept
//! beside it ([`crate::store::Authors`]; `docs/SESSIONS.md`, "Who wrote a version").
//!
//! **The same answer as blame's** ([`Session::blame`]): a character is its provenance root's
//! author's, so text an undo, redo or revert put back stays its first writer's. The author is the
//! owner of the writer that wrote it, else, for a writer nobody owns (several people's), the author
//! of the change that wrote it. A table's or a deck's value is the author's of the change that set
//! it. Nobody known: nobody is named.
//!
//! **It never stops a version.** Where the store can't say, the version is cut with less: without
//! the authors of a part, or of all of it.
//!
//! **Only when the store keeps them** ([`DocStore::keeps_history_details`], off by default): with
//! the history details off nothing here is computed, and every version is cut without authors.

use std::collections::BTreeSet;

use super::*;
use crate::elem::Value;
use crate::store::{Authors, ElemFacet, ElemOpKind, StoredEffect};

/// Whose a stretch is, before the changes are looked up.
#[derive(Debug, Clone, Copy)]
enum Whose<'a> {
    Person(&'a str),
    Change(Option<Seq>),
}

impl Session {
    /// Whether the doc's store keeps the history details ([`DocStore::keeps_history_details`]):
    /// who wrote and who named each version, and the windows of the undo steps an undo or a redo
    /// made. Off, none of them is computed: the store would keep none.
    pub(super) fn keeps_details(&self, st: &State) -> bool {
        self.store(st).is_ok_and(|s| s.keeps_history_details())
    }

    /// `version`, a version of the doc as it is now, with who wrote it.
    pub(super) fn cut_with_authors(&self, st: &mut State, version: Version) -> Cut {
        let authors = self.authors_now(st, &version.content);
        Cut {
            version,
            authors,
            named_by: None,
        }
    }

    /// Who wrote the doc as it is now, whose content is `content`.
    pub(super) fn authors_now(
        &self,
        st: &mut State,
        content: &[(String, Neutral)],
    ) -> Option<Authors> {
        if !self.keeps_details(st) {
            return None;
        }
        if self.structured {
            return self.value_authors(st, content, &[]);
        }
        self.prov(st).ok()?;
        self.owners(st).ok()?;
        self.text_authors(st, st.prov.as_ref()?, &st.texts)
    }

    /// Who wrote `texts`, whose provenance map is `prov`.
    pub(super) fn text_authors(
        &self,
        st: &State,
        prov: &Prov,
        texts: &SharedTexts,
    ) -> Option<Authors> {
        if !self.keeps_details(st) {
            return None;
        }
        prof!("session.version_authors");
        let store = self.store(st).ok()?;
        let owners = st.owners.as_ref()?;
        if !prov.aligned(texts) {
            return None;
        }
        // the plant: text put back is its restorer's
        let by_restorer = crate::beta_plant::planted("version-authors-by-restorer");
        let writer = |r: &super::super::prov::Run| match by_restorer {
            true => r.id.client,
            false => r.root.unwrap_or(r.id).client,
        };
        let mut told: Vec<Vec<(u64, Whose<'_>)>> = Vec::with_capacity(texts.len());
        for (root, text) in texts {
            let runs = prov.query(root, text, 0, text.len());
            let mut out = Vec::with_capacity(runs.len());
            let (mut k, mut at) = (0, 0);
            while let Some(r) = runs.get(k) {
                if let Some(o) = owners.get(&writer(r)) {
                    out.push((r.bytes.into(), Whose::Person(o)));
                    at += r.bytes as usize;
                    k += 1;
                    continue;
                }
                // a writer nobody owns: its changes say who, each for its own characters
                let (first, lo) = (k, at);
                while let Some(r) = runs.get(k).filter(|r| !owners.contains_key(&writer(r))) {
                    at += r.bytes as usize;
                    k += 1;
                }
                let (clock, units) = (st.doc.max_clock(), st.doc.units());
                let runs = &runs[first..k];
                match blame::pieces(store, self.doc_id, clock, units, text, runs, lo) {
                    Ok(ps) => out.extend(
                        ps.iter()
                            .map(|p| ((p.end - p.start) as u64, Whose::Change(p.seq))),
                    ),
                    Err(_) => out.push(((at - lo) as u64, Whose::Change(None))),
                }
            }
            told.push(out);
        }
        Some(self.authors_of(store, told))
    }

    /// Who set each text value of `content`, a table's or a deck's, in its order: as the store has
    /// it, with the ops of an outside save (`save`) that isn't stored yet on top.
    pub(super) fn value_authors(
        &self,
        st: &State,
        content: &[(String, Neutral)],
        save: &[ElemRoot],
    ) -> Option<Authors> {
        if !self.keeps_details(st) {
            return None;
        }
        prof!("session.version_authors");
        let store = self.store(st).ok()?;
        let held = store.value_changes(self.doc_id).ok()?;
        let mut over: HashMap<(&str, &str), Whose<'_>> = HashMap::new();
        for r in save {
            for o in &r.ops {
                let sets = match o.kind {
                    ElemOpKind::Insert => !matches!(o.value_after, None | Some(Value::Null)),
                    k => k.facet() == ElemFacet::Value,
                };
                if sets && o.effect != StoredEffect::None {
                    let by = match o.restores {
                        Some((seq, _)) => Whose::Change(Some(seq)),
                        None => Whose::Person(EXTERNAL_PID),
                    };
                    over.insert((r.root.as_str(), o.key.as_str()), by);
                }
            }
        }
        let mut told: Vec<Vec<(u64, Whose<'_>)>> = Vec::with_capacity(content.len());
        for (root, v) in content {
            let held = held.get(root);
            let stored = |key: &str| Whose::Change(held.and_then(|h| h.get(key)).copied());
            let whose = |key: &str| {
                let save = over.get(&(root.as_str(), key)).copied();
                save.unwrap_or_else(|| stored(key))
            };
            let one = |key: &str, x: &Value| matches!(x, Value::Str(_)).then(|| (1u64, whose(key)));
            told.push(match v {
                // (a file type's text root beside its lists: its writers aren't looked up)
                Neutral::Text(t) => vec![(t.len() as u64, Whose::Change(None))],
                Neutral::List(l) => l.iter().filter_map(|(k, x)| one(k.as_str(), x)).collect(),
                Neutral::Map(m) => m.iter().filter_map(|(k, x)| one(k, x)).collect(),
            });
        }
        Some(self.authors_of(store, told))
    }

    /// `told` with each change's author in its place.
    fn authors_of(&self, store: &DocStore, told: Vec<Vec<(u64, Whose<'_>)>>) -> Authors {
        let seqs: BTreeSet<Seq> = told
            .iter()
            .flatten()
            .filter_map(|(_, w)| match w {
                Whose::Change(seq) => *seq,
                Whose::Person(_) => None,
            })
            .collect();
        let infos = match store.change_infos(self.doc_id, &seqs) {
            Ok(infos) => infos,
            // one that can't be read says nothing of its own text alone
            Err(_) => seqs
                .iter()
                .filter_map(|s| store.change(self.doc_id, *s).ok()?.map(|i| (*s, i)))
                .collect(),
        };
        // the plant: a writer nobody owns is nobody
        let blind = crate::beta_plant::planted("version-authors-by-owner-alone");
        let mut out = Authors::default();
        for root in told {
            out.root();
            for (len, w) in root {
                let who = match w {
                    Whose::Person(p) => Some(p),
                    Whose::Change(seq) => seq
                        .filter(|_| !blind)
                        .and_then(|s| infos.get(&s))
                        .map(|i| i.author.as_str()),
                };
                out.push(len, who);
            }
        }
        out
    }
}
