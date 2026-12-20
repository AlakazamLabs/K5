//! The merge of an app's save: three-way, per unit; a clash names the unit, and the pack keeps
//! both whole files.
//!
//! **Why the base matters.** A photo app rewrites the whole sidecar from its catalog on every
//! save, so a field it didn't touch still holds its old value. Diffed against our last write,
//! that reads as the person reverting the agent's change; diffed against the image the app
//! saved on, it reads as no change, and the agent's value stays.
//!
//! **The kit elects the base; the pack merges from it.** Which images the file held, and who
//! wrote each, are facts the kit keeps with the doc's versions (k2-mpc-base, `docs/SESSIONS.md`,
//! "A save over the kit's write"); the pack never reads them from a file's content (an identity,
//! a value only one image has), and holds none of them in memory. The kit's rule rests on one
//! named assumption, **one outside writer at a time** (a sidecar's app leaves no owner file to
//! say otherwise), so a save was made on the last outside save or an image after it:
//! - the kit wrote nothing since the last outside save: it asks the pack once, from that save
//!   (what the file holds);
//! - it wrote since: it asks the pack from that save and from each image it wrote since, and
//!   takes the merge only if every one gives the same bytes; otherwise it keeps both. A save that
//!   read the kit's writes in merges; a stale one disagrees on exactly the units the kit wrote,
//!   and keeps both;
//! - otherwise (no outside save among the versions it reads, more kit images than its count) it
//!   keeps both without asking.
//!
//! So [`merge_app_save`] merges from the base it is handed, and nothing else: it answers from its
//! three inputs alone, as the kit asks of a pack's merge.
//!
//! **Per unit** ([`MergeUnit`]: a coupled develop group, else one key): only the understood
//! units merge; carried and derived ones are the app's save, byte-exact.
//! - ours (the doc, with the agent's edits) unchanged from the base: the app's save stands;
//! - the app's save unchanged from the base: ours is written into it;
//! - both changed, to the same value: nothing to do;
//! - both changed, differently: a [`Conflict`], never last-writer-wins.
//!
//! **A clash keeps both whole files.** [`merge_app_save`] reports each clash with the merge;
//! the pack ([`crate::pack::XmpPack`]) then answers the kit with a conflict, so the file holds
//! the person's save and the agent's version is kept whole (a version and the conflict copy).
//! Holding the agent's value per unit ([`Conflicts`], [`Conflicts::take`]) needs a store that
//! survives a restart: the kit's durable held conflicts. Until they land, the pack doesn't
//! hold any; [`Conflicts`] stays for them and is not wired in.
//!
//! Also a conflict, never a silent loss: an agent's develop change when the person changed the
//! process version (it changes how every slider reads), and an agent's change to a unit the
//! writer can't patch (a whole struct or list, or a property a JPEG holds in its Extended XMP).
//!
//! **Sidecar or JPEG** ([`XmpFile`]): each input may be either, and the units are the same
//! units. The merged file is the app's save, in its holder: a JPEG's image and every other
//! segment as the app saved them, with only its XMP segment rewritten. A DNG or TIFF save is
//! never written into ([`FileError::Dng`]).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use crate::file::{writable, FileError, XmpFile};
use crate::model::{class, hex, Class, Key, MergeUnit, Model, Path, Unit};
use crate::xmp::{Limits, NS_CRS};
use k2_mpc_base::index::Digest;

/// Which input of a merge failed to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    Base,
    Ours,
    Theirs,
}

/// Why a merge produced nothing. The kit then keeps both (its conflict copy).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MergeError {
    #[error("the {0:?} file's XMP can't be read: {1}")]
    Read(Which, FileError),
    /// The merged file can't be written: a DNG, a unit in Extended XMP, a packet too big for
    /// a JPEG segment, or its read-back check.
    #[error("the merged file can't be written: {0}")]
    Write(FileError),
    /// A held conflict's units can't be written: a bug, never written.
    #[error("the merged file failed its check")]
    Check,
}

/// Why a unit is a conflict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConflictWhy {
    /// The person and the agent both changed it, differently.
    BothChanged,
    /// The agent changed a develop unit and the person changed the process version.
    ProcessVersion,
    /// The agent changed a unit the writer can't patch (a whole struct or list, or a
    /// property a JPEG holds in its Extended XMP).
    NotPatchable,
}

/// One held conflict: the unit, and its value at the base, the person's (in the file) and the
/// agent's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    /// Stable: the same clash has the same id.
    pub id: String,
    pub unit: MergeUnit,
    pub why: ConflictWhy,
    pub base: BTreeMap<Key, Unit>,
    pub person: BTreeMap<Key, Unit>,
    pub agent: BTreeMap<Key, Unit>,
}

/// What a merge made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merged {
    /// The merged file: the app's save (a sidecar or a JPEG), with the agent's units written
    /// in.
    pub bytes: Vec<u8>,
    /// The units of ours written into the app's save.
    pub applied: Vec<MergeUnit>,
    pub conflicts: Vec<Conflict>,
}

fn read<'a>(b: &'a [u8], w: Which, l: &Limits) -> Result<XmpFile<'a>, MergeError> {
    XmpFile::read(b, l).map_err(|e| MergeError::Read(w, e))
}

fn canon(m: &BTreeMap<Key, Unit>) -> String {
    let mut s = String::new();
    for (k, u) in m {
        let ks = k.to_string();
        let us = format!("{u:?}");
        s.push_str(&format!("{}:{ks}{}:{us};", ks.len(), us.len()));
    }
    s
}

fn conflict(
    unit: MergeUnit,
    why: ConflictWhy,
    base: BTreeMap<Key, Unit>,
    person: BTreeMap<Key, Unit>,
    agent: BTreeMap<Key, Unit>,
) -> Conflict {
    let seed = format!(
        "{unit}\n{}\n{}\n{}",
        canon(&base),
        canon(&person),
        canon(&agent)
    );
    Conflict {
        id: hex(Digest::of(seed.as_bytes()).as_bytes())[..12].to_owned(),
        unit,
        why,
        base,
        person,
        agent,
    }
}

/// Whether the writer can bring a unit to `want` in `theirs` (whose model is `mt`): text, a
/// language or a keyword member, in a property the packet holds in that shape, and not in a
/// JPEG's Extended XMP.
fn patchable(theirs: &XmpFile<'_>, mt: &Model, keys: &BTreeMap<Key, Unit>) -> bool {
    keys.iter().all(|(k, u)| {
        !matches!(u, Unit::Whole(_))
            && !theirs.in_extended(&k.ns, k.name())
            && match &k.path {
                Path::Prop(_) => true,
                Path::Lang(n, _) | Path::Member(n, _) => {
                    !matches!(mt.get(&Key::prop(&k.ns, n)), Some(Unit::Whole(_)))
                }
            }
    })
}

/// Merge an app's save (`theirs`) with ours from `base`. Each may be a sidecar or a JPEG; the
/// merged file is `theirs` with ours written into its XMP. The caller chooses `base`: the kit
/// elects it (the module's head).
pub fn merge_app_save(
    base: &[u8],
    ours: &[u8],
    theirs: &[u8],
    limits: &Limits,
) -> Result<Merged, MergeError> {
    writable(theirs).map_err(MergeError::Write)?;
    let mb = read(base, Which::Base, limits)?.model();
    let mo = read(ours, Which::Ours, limits)?.model();
    let ft = read(theirs, Which::Theirs, limits)?;
    merge_models(&mb, &mo, &ft, limits)
}

/// The merge of `ft` (the app's save) with `mo` (ours) from `mb` (the base), per unit.
fn merge_models(
    mb: &Model,
    mo: &Model,
    ft: &XmpFile<'_>,
    limits: &Limits,
) -> Result<Merged, MergeError> {
    let mt = ft.model();
    let mut units: BTreeSet<MergeUnit> = BTreeSet::new();
    for m in [mb, mo, &mt] {
        for k in m.units.keys() {
            if class(&k.ns, k.name()) == Class::Understood {
                units.insert(MergeUnit::of(k));
            }
        }
    }
    let process = MergeUnit::Group("process");
    let process_changed = mt.in_unit(&process) != mb.in_unit(&process);
    let mut applied = Vec::new();
    let mut conflicts = Vec::new();
    let mut want = mt.clone();
    for u in units {
        let (vb, vo, vt) = (mb.in_unit(&u), mo.in_unit(&u), mt.in_unit(&u));
        if vo == vb || vo == vt {
            continue;
        }
        let develop = match &u {
            MergeUnit::Group(_) => true,
            MergeUnit::Key(k) => k.ns == NS_CRS,
        };
        if vt != vb {
            conflicts.push(conflict(u, ConflictWhy::BothChanged, vb, vt, vo));
        } else if develop && process_changed {
            conflicts.push(conflict(u, ConflictWhy::ProcessVersion, vb, vt, vo));
        } else if !patchable(ft, &mt, &vo) || !patchable(ft, &mt, &vt) {
            conflicts.push(conflict(u, ConflictWhy::NotPatchable, vb, vt, vo));
        } else {
            for k in vt.keys() {
                want.units.remove(k);
            }
            want.units.extend(vo);
            applied.push(u);
        }
    }
    let bytes = ft
        .write_model(&mt, &want, limits)
        .map_err(MergeError::Write)?;
    Ok(Merged {
        bytes,
        applied,
        conflicts,
    })
}

/// Which value a conflict's taker keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// The person's: already in the file; the record goes.
    Person,
    /// The agent's: written into the file.
    Agent,
}

/// Why a conflict couldn't be taken.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TakeError {
    #[error("no conflict {0}")]
    NotFound(String),
    /// The file's unit no longer holds the person's value: read it again.
    #[error("the photo changed since the conflict; read it again")]
    Stale,
    #[error("the agent's value can't be written: {0}")]
    Merge(MergeError),
}

/// The held conflicts of one sidecar or JPEG, in memory. **Not used by the pack:** a restart
/// would lose them, so until the kit's durable held conflicts land a clash keeps both whole
/// files instead ([`crate::pack::XmpPack`]).
#[derive(Debug, Default)]
pub struct Conflicts {
    held: Mutex<Vec<Conflict>>,
}

impl Conflicts {
    /// Hold `new` (a clash already held is held once).
    pub fn hold(&self, new: impl IntoIterator<Item = Conflict>) {
        let mut h = self.held.lock().unwrap_or_else(|e| e.into_inner());
        for c in new {
            if !h.iter().any(|x| x.id == c.id) {
                h.push(c);
            }
        }
    }

    /// The held conflicts, oldest first.
    pub fn list(&self) -> Vec<Conflict> {
        self.held.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Take conflict `id`'s `side` against the sidecar as it is now (`current`). The person's
    /// side drops the record and writes nothing (`None`); the agent's writes its value, and
    /// only if the file still holds the person's ([`TakeError::Stale`] otherwise).
    pub fn take(
        &self,
        id: &str,
        side: Side,
        current: &[u8],
        limits: &Limits,
    ) -> Result<Option<Vec<u8>>, TakeError> {
        let mut h = self.held.lock().unwrap_or_else(|e| e.into_inner());
        let at = h
            .iter()
            .position(|c| c.id == id)
            .ok_or_else(|| TakeError::NotFound(id.to_owned()))?;
        let out = match side {
            Side::Person => None,
            Side::Agent => {
                let c = &h[at];
                writable(current).map_err(|e| TakeError::Merge(MergeError::Write(e)))?;
                let f = XmpFile::read(current, limits)
                    .map_err(|e| TakeError::Merge(MergeError::Read(Which::Theirs, e)))?;
                let now = f.model();
                if now.in_unit(&c.unit) != c.person {
                    return Err(TakeError::Stale);
                }
                if !patchable(&f, &now, &c.agent) || !patchable(&f, &now, &c.person) {
                    return Err(TakeError::Merge(MergeError::Check));
                }
                let mut want = now.clone();
                for k in c.person.keys() {
                    want.units.remove(k);
                }
                want.units.extend(c.agent.clone());
                let out = f.write_model(&now, &want, limits);
                Some(out.map_err(|e| TakeError::Merge(MergeError::Write(e)))?)
            }
        };
        h.remove(at);
        Ok(out)
    }
}
