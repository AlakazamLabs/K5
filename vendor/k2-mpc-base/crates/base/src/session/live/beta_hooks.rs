//! Test builds only: what the native engine Beta's rows (`session/native_beta_tests.rs`) read
//! of a session.

use crate::session::error::Result;
use crate::store::Seq;

impl super::Session {
    /// Whether the session's doc runs on the native engine.
    pub(crate) fn is_native_for_tests(&self) -> Result<bool> {
        Ok(self.lock()?.doc.is_native())
    }

    /// The live text of `root` and whether its index, if built, is that text's counted afresh
    /// (`text/live.rs`).
    pub(crate) fn text_index_for_tests(&self, root: &str) -> Result<(String, Option<bool>)> {
        let st = self.lock()?;
        let (i, text) = self.text_of(&st, root)?;
        Ok((text.as_str().to_owned(), st.texts[i].1.index_holds()))
    }

    /// The live text of `root` with the index the session holds it by, and the engine's text read
    /// afresh.
    pub(crate) fn live_and_engine_text_for_tests(
        &self,
        root: &str,
    ) -> Result<(crate::SharedText, String)> {
        let st = self.lock()?;
        let (i, _) = self.text_of(&st, root)?;
        Ok((crate::SharedText::clone(&st.texts[i].1), st.doc.text(root)?))
    }

    /// Who each character of `root` is from, in order, as `(pid, characters)`: as blame names it, its
    /// provenance root's writer's owner, else (a writer nobody owns: the shared one) the author of the
    /// change that wrote it; read off the kept map, checked against one rebuilt from the engine and the
    /// store.
    pub(crate) fn authors_for_tests(&self, root: &str) -> Result<Vec<(String, usize)>> {
        let mut st = self.lock()?;
        let st = &mut *st;
        self.prov(st)?;
        let fresh = self.rebuild_prov(st)?;
        let kept = st.prov.as_ref().expect("just built");
        assert_eq!(
            kept.differs(&fresh),
            None,
            "the kept map is the rebuilt one"
        );
        let text = self.text_of(st, root)?.1;
        let store = self.store(st)?;
        let runs = kept.query(root, text, 0, text.len());
        let mut out = Vec::<(String, usize)>::new();
        if crate::beta_plant::planted("authors-by-the-writer") {
            // the plant: the helper as it was, the provenance root's writer's owner alone
            let mut at = 0;
            for r in runs {
                let client = r.root.unwrap_or(r.id).client;
                let pid = store.client_owner(self.doc_id, client)?.unwrap_or_default();
                let n = text[at..at + r.bytes as usize].chars().count();
                at += r.bytes as usize;
                match out.last_mut() {
                    Some(l) if l.0 == pid => l.1 += n,
                    _ => out.push((pid, n)),
                }
            }
            return Ok(out);
        }
        let pieces = super::blame::pieces(
            store,
            self.doc_id,
            st.doc.max_clock(),
            st.doc.units(),
            text,
            &runs,
            0,
        )?;
        let seqs = pieces.iter().filter_map(|p| p.seq).collect();
        let infos = store.change_infos(self.doc_id, &seqs)?;
        for p in pieces {
            let owner = store.client_owner(self.doc_id, p.client)?;
            let by_change = p.seq.and_then(|s| infos.get(&s)).map(|i| i.author.clone());
            let pid = owner.or(by_change).unwrap_or_default();
            let n = text[p.start..p.end].chars().count();
            match out.last_mut() {
                Some(l) if l.0 == pid => l.1 += n,
                _ => out.push((pid, n)),
            }
        }
        Ok(out)
    }

    /// Cut the session's native doc now (`false` on Yrs: nothing to cut).
    pub(crate) fn cut_for_tests(&self) -> bool {
        #[cfg(feature = "native")]
        return matches!(self.cut_now(), super::native_cut::CutRun::Cut { .. });
        #[cfg(not(feature = "native"))]
        false
    }

    /// The changes whose stored record is taken for wrong (`session/record_check.rs`), every one
    /// judged, also where a revert wouldn't, and how many that is.
    pub(crate) fn misrecorded_for_tests(&self) -> Result<(Vec<Seq>, usize)> {
        let mut st = self.lock()?;
        let store = self.store(&st)?.clone();
        let (wrong, judged) = self.judge_records(&mut st, &store, Seq::MAX)?;
        Ok((wrong.into_iter().collect(), judged))
    }

    /// Whether `c` is an id a connection of this doc has gone by, so no connection is given it again.
    pub(crate) fn id_gone_by_for_tests(&self, c: crate::doc::ClientId) -> Result<bool> {
        Ok(self.lock()?.lives.names(c))
    }

    /// Load the doc again from its store, as after an engine fault.
    pub(crate) fn reload_for_tests(&self) -> Result<()> {
        let mut st = self.lock()?;
        self.recover(&mut st, "a test's reload");
        Ok(())
    }

    /// The codec limits the session's native doc's records are written under (`None` on Yrs).
    #[cfg(feature = "native")]
    pub(crate) fn native_limits_for_tests(&self) -> Result<Option<kessel_crdt::codec::Limits>> {
        Ok(self.lock()?.doc.native_limits())
    }

    /// The engine records the store holds for the session's native doc, its current
    /// generation's, in index order (`None` on Yrs).
    #[cfg(feature = "native")]
    pub(crate) fn native_records_for_tests(&self) -> Result<Option<Vec<Vec<u8>>>> {
        let st = self.lock()?;
        if !st.doc.is_native() {
            return Ok(None);
        }
        let store = self.store(&st)?;
        let gens = st.doc.native_gens_key()?;
        let Some(g) = store.native_gen(&gens, self.doc_id)? else {
            return Ok(Some(Vec::new()));
        };
        let rows = store.native_rows(self.doc_id, g.gen)?;
        Ok(Some(rows.into_iter().map(|(_, b)| b).collect()))
    }

    /// The session's native doc as its cuts left it (`None` on Yrs): the generation its store
    /// holds, its changes in total and its changes since its last cut.
    #[cfg(feature = "native")]
    pub(crate) fn native_cut_state_for_tests(
        &self,
    ) -> Result<Option<(crate::store::NativeGen, u64, u64)>> {
        let st = self.lock()?;
        let Some(g) = st.doc.native_gen() else {
            return Ok(None);
        };
        Ok(Some((
            g,
            st.doc.native_changes()?,
            st.doc.native_changes_since_cut(),
        )))
    }

    /// Whether the session's native doc is due a cut, and why (`None` on Yrs or when nothing
    /// is due).
    #[cfg(feature = "native")]
    pub(crate) fn native_cut_due_for_tests(&self) -> Result<Option<super::super::CutDue>> {
        Ok(self.lock()?.doc.native_cut_due().map(|(due, _)| due))
    }

    /// The head and the stable point of the session's native doc, as its engine names them.
    #[cfg(feature = "native")]
    pub(crate) fn native_head_for_tests(&self) -> Result<(String, String)> {
        let st = self.lock()?;
        let d = st.doc.native_engine()?;
        Ok((
            format!("{:?}", d.head_for_tests()),
            format!("{:?}", d.stable_for_tests()),
        ))
    }

    /// The engine's heap figure for the session's native doc (`None` on Yrs).
    #[cfg(feature = "native")]
    pub(crate) fn native_heap_for_tests(&self) -> Result<Option<u64>> {
        Ok(self.lock()?.doc.native_heap_bytes())
    }

    /// The cut cadence the session's native doc runs under (`None` on Yrs).
    #[cfg(feature = "native")]
    pub(crate) fn native_cut_cadence_for_tests(&self) -> Result<Option<super::super::CutCadence>> {
        Ok(self.lock()?.doc.native_cut_cadence())
    }
}

/// Whether `bytes` are a text-only disk replica's stored form.
pub(crate) fn is_text_replica_for_tests(bytes: &[u8]) -> bool {
    super::text_replica::is_text_replica(bytes)
}
