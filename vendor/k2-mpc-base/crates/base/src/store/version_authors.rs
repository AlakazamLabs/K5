//! Who wrote what in each version of a live doc, and who gave a version its name
//! (`docs/SESSIONS.md`, "Who wrote a version").
//!
//! A version holds text, and its header names who changed the doc since the one before it: not who
//! wrote which part. The change records tell that only while they are kept. So a version keeps it
//! beside itself, as blame had it for the live text when the version was cut.
//!
//! **Only with the history details on** ([`super::StoreSettings::with_history_details`], off by
//! default; or in a store that already has their bit, [`DocStore::keeps_history_details`]). Off,
//! no row is written and a session computes none: versions keep no authors, nobody is known to have
//! named one. On, three per-doc tables, and the transaction of the first row stamps the required
//! feature [`super::FEATURE_HISTORY_DETAILS`] (never cleared):
//!
//! - `version_people`: `(doc, n)` → person `n` of this doc (record version 1). **The one place a
//!   name is**: the two others hold numbers, so an erasure renames one row here, and a later one
//!   under the pseudonym finds the same numbers. Numbers start at 1 and are never used again.
//! - `version_authors`: `(doc, version)` → the version's authors and its namer (record version 1).
//!   Per root, in the order the version keeps them, runs of (length, person): a text's length in
//!   bytes, as the version held it when it was cut (a purge's cuts are in those coordinates too,
//!   [`super::Redaction`]); a table's or a deck's in text values, empty ones counted. Person 0:
//!   nobody known.
//! - `blob_version_namers`: `(doc, version)` → who named an any-file doc's version.
//!
//! **Numbers, never writers.** A writer (the engine's client) can be several people's, and an
//! engine switch gives every writer a new id. A person's number stays.
//!
//! **The original needs no row:** all of it is its one author's ([`VersionReason::Import`]), in
//! versions from before these tables too.
//!
//! **A row is for one version, not for an id.** It holds the version's position and time, and the
//! namer's holds a digest of the name: an older kit can drop the last version and give its id to
//! another, or give a version another name, and knows nothing of these rows. One that doesn't fit
//! reads as none, never as somebody's. Rows whose version is gone go with the next one written.
//!
//! Each table is made by its first row, in the transaction that stores the version or the name,
//! which stamps the bit. A row this kit can't read (another version's, or damaged) reads as none.
//!
//! **An older kit** (v0.28.3 and before) doesn't know the bit and refuses the store at open
//! (`StoreError::UnknownFeatures`, `MPC-E502`, "bit 4"), its bytes unchanged: it would otherwise
//! refuse every rewrite of it, and so every purge and erasure. A store written with the history
//! details off has neither the tables nor the bit.

use std::collections::HashMap;

use redb::{ReadableTable, TableDefinition, TableHandle, WriteTransaction};

use super::blob::{self, BLOB_VERSIONS};
use super::enc::{R, W};
use super::history::has_table;
use super::{dec_version, DocId, DocStore, Seq, StoreError, Version, VersionId, VersionReason};
use super::{ORIGINAL_NAME, VERSIONS};
use crate::doc::Neutral;
use crate::elem::Value;

/// `(doc, n)` → person `n`'s id, or their pseudonym after an erasure.
pub(super) const VERSION_PEOPLE: TableDefinition<(u64, u64), &[u8]> =
    TableDefinition::new("version_people");
/// `(doc, version)` → who wrote a live doc's version, and who named it.
pub(super) const VERSION_AUTHORS: TableDefinition<(u64, u64), &[u8]> =
    TableDefinition::new("version_authors");
/// `(doc, version)` → who named an any-file doc's version.
pub(super) const BLOB_VERSION_NAMERS: TableDefinition<(u64, u64), &[u8]> =
    TableDefinition::new("blob_version_namers");

/// The rows' layout version, of all three tables.
const RECORD_VERSION: u8 = 1;

/// What a digest of a version's name is made with: it says whether the name is still the one its
/// namer gave, and goes with it.
const NAME_KEY: &[u8] = b"k2-mpc: who named this version";

/// Who wrote a version, as a session cuts it: per root, in the version's order, runs of (length,
/// person), `0` for nobody known.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Authors {
    people: Vec<String>,
    at: HashMap<String, u32>,
    roots: Vec<Vec<(u64, u32)>>,
}

impl Authors {
    /// The next root, in the version's order.
    pub(crate) fn root(&mut self) {
        self.roots.push(Vec::new());
    }

    /// `len` more of the root's text (bytes) or of its text values, by `who`.
    pub(crate) fn push(&mut self, len: u64, who: Option<&str>) {
        if len == 0 {
            return;
        }
        let n = match who {
            None => 0,
            Some(p) => match self.at.get(p) {
                Some(n) => *n,
                None => {
                    self.people.push(p.to_owned());
                    let n = self.people.len() as u32;
                    self.at.insert(p.to_owned(), n);
                    n
                }
            },
        };
        let runs = self.roots.last_mut().expect("a root");
        match runs.last_mut() {
            Some(l) if l.1 == n => l.0 += len,
            _ => runs.push((len, n)),
        }
    }

    /// All of `content` by `who`.
    fn all(content: &[(String, Neutral)], who: &str) -> Self {
        let mut a = Self::default();
        for (_, v) in content {
            a.root();
            a.push(length(v), Some(who));
        }
        a
    }

    /// Whether it tells of all of `content` and of no more.
    fn fits(&self, content: &[(String, Neutral)]) -> bool {
        self.roots.len() == content.len()
            && self
                .roots
                .iter()
                .zip(content)
                .all(|(r, (_, v))| r.iter().map(|x| x.0).sum::<u64>() == length(v))
    }

    /// Per root, its runs: each a length and who wrote it.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn runs(&self) -> Vec<Vec<(u64, Option<&str>)>> {
        let name = |n: u32| (n > 0).then(|| self.people[n as usize - 1].as_str());
        self.roots
            .iter()
            .map(|r| r.iter().map(|(len, n)| (*len, name(*n))).collect())
            .collect()
    }
}

/// What a root's runs add up to: a text's bytes, a table's or a deck's text values.
fn length(v: &Neutral) -> u64 {
    let texts = |x: &Value| matches!(x, Value::Str(_));
    match v {
        Neutral::Text(t) => t.len() as u64,
        Neutral::List(l) => l.iter().filter(|(_, x)| texts(x)).count() as u64,
        Neutral::Map(m) => m.values().filter(|x| texts(x)).count() as u64,
    }
}

/// A version as a session hands it to the store: with who wrote it, when that could be told, and
/// who gave it its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Cut {
    pub version: Version,
    pub authors: Option<Authors>,
    pub named_by: Option<String>,
}

impl From<Version> for Cut {
    fn from(version: Version) -> Self {
        Self {
            version,
            authors: None,
            named_by: None,
        }
    }
}

/// One `version_authors` row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Row {
    seq: Seq,
    at_ms: u64,
    namer: Option<Namer>,
    roots: Option<Vec<Vec<(u64, u32)>>>,
}

/// Who named a version: the person's number and the digest of the name they gave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Namer {
    who: u32,
    name: u64,
}

impl Namer {
    fn new(who: u32, name: &str) -> Self {
        Self {
            who,
            name: digest(name),
        }
    }

    /// The person, if `name` is the one they gave.
    fn of(&self, name: Option<&str>) -> Option<u32> {
        (name.map(digest) == Some(self.name)).then_some(self.who)
    }
}

fn digest(name: &str) -> u64 {
    let h = crate::hash::hmac(NAME_KEY, name.as_bytes());
    u64::from_le_bytes(h[..8].try_into().expect("32 bytes"))
}

fn enc_person(pid: &str) -> Vec<u8> {
    let mut w = W::default();
    w.u8(RECORD_VERSION).str(pid);
    w.0
}

fn dec_person(b: &[u8]) -> Result<String, StoreError> {
    let mut r = R::new(b, "version person");
    version_of(&mut r, "version person")?;
    let p = r.str()?;
    r.end()?;
    Ok(p)
}

fn version_of(r: &mut R<'_>, what: &'static str) -> Result<(), StoreError> {
    match r.u8()? {
        RECORD_VERSION => Ok(()),
        _ => Err(StoreError::Corrupt(what)),
    }
}

fn enc_namer(n: &Namer) -> Vec<u8> {
    let mut w = W::default();
    w.u8(RECORD_VERSION).var(n.who.into()).u64(n.name);
    w.0
}

fn dec_namer(b: &[u8]) -> Result<Namer, StoreError> {
    let mut r = R::new(b, "version namer");
    version_of(&mut r, "version namer")?;
    let n = namer_in(&mut r)?;
    r.end()?;
    Ok(n)
}

fn namer_in(r: &mut R<'_>) -> Result<Namer, StoreError> {
    Ok(Namer {
        who: number(r)?.ok_or(StoreError::Corrupt("version namer"))?,
        name: r.u64()?,
    })
}

/// A person's number, `None` for 0.
fn number(r: &mut R<'_>) -> Result<Option<u32>, StoreError> {
    let n = u32::try_from(r.var()?).map_err(|_| StoreError::Corrupt("version person"))?;
    Ok((n > 0).then_some(n))
}

fn enc_row(x: &Row) -> Vec<u8> {
    let mut w = W::default();
    w.u8(RECORD_VERSION).u64(x.seq).u64(x.at_ms);
    match &x.namer {
        None => w.u8(0),
        Some(n) => w.u8(1).var(n.who.into()).u64(n.name),
    };
    match &x.roots {
        None => w.u8(0),
        Some(roots) => {
            w.u8(1).var(roots.len() as u64);
            for runs in roots {
                w.var(runs.len() as u64);
                for (len, who) in runs {
                    w.var(*len).var((*who).into());
                }
            }
            &mut w
        }
    };
    w.0
}

fn dec_row(b: &[u8]) -> Result<Row, StoreError> {
    const WHAT: &str = "version authors";
    let mut r = R::new(b, WHAT);
    version_of(&mut r, WHAT)?;
    let (seq, at_ms) = (r.u64()?, r.u64()?);
    let namer = match r.u8()? {
        0 => None,
        1 => Some(namer_in(&mut r)?),
        _ => return Err(StoreError::Corrupt(WHAT)),
    };
    let roots = match r.u8()? {
        0 => None,
        1 => {
            // each root, and each run, takes a byte at least: no count asks for more than is left
            let n = count(&mut r, WHAT)?;
            let mut roots = Vec::with_capacity(n);
            for _ in 0..n {
                let k = count(&mut r, WHAT)?;
                let mut runs = Vec::with_capacity(k);
                for _ in 0..k {
                    runs.push((r.var()?, number(&mut r)?.unwrap_or(0)));
                }
                roots.push(runs);
            }
            Some(roots)
        }
        _ => return Err(StoreError::Corrupt(WHAT)),
    };
    r.end()?;
    Ok(Row {
        seq,
        at_ms,
        namer,
        roots,
    })
}

fn count(r: &mut R<'_>, what: &'static str) -> Result<usize, StoreError> {
    let n = r.var()?;
    match usize::try_from(n) {
        Ok(n) if n <= r.left() => Ok(n),
        _ => Err(StoreError::Corrupt(what)),
    }
}

/// Whether the kit gave the version its name, so nobody did: the original's, and a switch of
/// engine's.
fn kits_name(v: &Version) -> bool {
    let n = v.name.as_deref();
    (v.reason == VersionReason::Import && n == Some(ORIGINAL_NAME))
        || (v.reason == VersionReason::Named
            && n == Some(super::engine_switch::SWITCH_VERSION_NAME))
}

/// The rows of `table` of doc `id`, in `w`; none when the store has no such table.
fn rows_in(
    w: &WriteTransaction,
    table: TableDefinition<(u64, u64), &'static [u8]>,
    id: DocId,
) -> Result<Vec<(u64, Vec<u8>)>, StoreError> {
    if !has_table(w, table.name())? {
        return Ok(Vec::new());
    }
    let t = w.open_table(table)?;
    let mut out = Vec::new();
    for kv in t.range((id, 0)..=(id, u64::MAX))? {
        let (k, v) = kv?;
        out.push((k.value().1, v.value().to_vec()));
    }
    Ok(out)
}

/// The numbers of `who` in doc `id`, in order, in `w`: who has none yet gets the next.
fn numbers<'a>(
    w: &WriteTransaction,
    id: DocId,
    who: impl Iterator<Item = &'a str>,
) -> Result<Vec<u32>, StoreError> {
    let mut known: HashMap<String, u32> = HashMap::new();
    let mut last = 0u64;
    for (n, b) in rows_in(w, VERSION_PEOPLE, id)? {
        last = n;
        if let (Ok(p), Ok(n)) = (dec_person(&b), u32::try_from(n)) {
            known.entry(p).or_insert(n);
        }
    }
    let mut out = Vec::new();
    for p in who {
        let n = match known.get(p) {
            Some(n) => *n,
            None => {
                last += 1;
                let n = u32::try_from(last).map_err(|_| StoreError::Corrupt("version person"))?;
                w.open_table(VERSION_PEOPLE)?
                    .insert((id, last), enc_person(p).as_slice())?;
                known.insert(p.to_owned(), n);
                n
            }
        };
        out.push(n);
    }
    Ok(out)
}

/// The row of a version just stored as `vid`, in `w`, its transaction. A version nothing is known
/// of gets none, and none is written unless the store keeps the history details (`keep`:
/// [`DocStore::keeps_history_details`]); the first row stamps [`super::FEATURE_HISTORY_DETAILS`].
pub(super) fn put_in(
    w: &WriteTransaction,
    id: DocId,
    vid: VersionId,
    seq: Seq,
    c: &Cut,
    keep: bool,
) -> Result<(), StoreError> {
    if !keep {
        return Ok(());
    }
    // the plant: a version is stored without its authors
    let authors = c
        .authors
        .as_ref()
        .filter(|_| !crate::beta_plant::planted("version-without-authors"));
    let fit = authors.filter(|a| a.fits(&c.version.content));
    debug_assert_eq!(authors.is_some(), fit.is_some(), "the authors' runs");
    let name = c.version.name.as_deref();
    let named = c.named_by.as_deref().zip(name);
    sweep(w, id)?;
    if fit.is_none() && named.is_none() {
        return Ok(());
    }
    let people = fit.map_or(&[][..], |a| &a.people);
    let who = people.iter().map(String::as_str);
    stamp(w)?;
    let nos = numbers(w, id, who.chain(named.map(|x| x.0)))?;
    let no = |n: &u32| if *n == 0 { 0 } else { nos[*n as usize - 1] };
    let row = Row {
        seq,
        at_ms: c.version.at_ms,
        namer: named.map(|(_, name)| Namer::new(nos[nos.len() - 1], name)),
        roots: fit.map(|a| {
            let runs = |r: &Vec<(u64, u32)>| r.iter().map(|(len, n)| (*len, no(n))).collect();
            a.roots.iter().map(runs).collect()
        }),
    };
    w.open_table(VERSION_AUTHORS)?
        .insert((id, vid), enc_row(&row).as_slice())?;
    Ok(())
}

/// Version `vid`, already stored under its new name, was named by `by` (`None`: not told), in `w`.
pub(super) fn name_in(
    w: &WriteTransaction,
    id: DocId,
    vid: VersionId,
    v: &Version,
    by: Option<&str>,
    keep: bool,
) -> Result<(), StoreError> {
    if !keep {
        return Ok(());
    }
    let held = match has_table(w, VERSION_AUTHORS.name())? {
        true => w
            .open_table(VERSION_AUTHORS)?
            .get((id, vid))?
            .and_then(|b| dec_row(b.value()).ok()),
        false => None,
    };
    let held = held.filter(|r| (r.seq, r.at_ms) == (v.seq, v.at_ms));
    let namer = match by.zip(v.name.as_deref()) {
        Some((by, name)) => Some(Namer::new(numbers(w, id, std::iter::once(by))?[0], name)),
        None => None,
    };
    let row = Row {
        seq: v.seq,
        at_ms: v.at_ms,
        namer,
        roots: held.and_then(|r| r.roots),
    };
    if row.namer.is_some() || row.roots.is_some() {
        stamp(w)?;
        w.open_table(VERSION_AUTHORS)?
            .insert((id, vid), enc_row(&row).as_slice())?;
    } else {
        drop_in(w, id, &[vid])?;
    }
    Ok(())
}

/// Any-file version `vid` was given `name` by `by` (`None`: not told), in `w`.
pub(super) fn name_blob_in(
    w: &WriteTransaction,
    id: DocId,
    vid: VersionId,
    name: &str,
    by: Option<&str>,
    keep: bool,
) -> Result<(), StoreError> {
    if !keep {
        return Ok(());
    }
    let Some(by) = by else {
        return drop_blob_in(w, id, &[vid]);
    };
    stamp(w)?;
    let who = numbers(w, id, std::iter::once(by))?[0];
    w.open_table(BLOB_VERSION_NAMERS)?
        .insert((id, vid), enc_namer(&Namer::new(who, name)).as_slice())?;
    Ok(())
}

/// The store keeps the history details from this transaction on: it is stamped with
/// [`super::FEATURE_HISTORY_DETAILS`], never cleared, before any of their rows is written.
pub(super) fn stamp(w: &WriteTransaction) -> Result<(), StoreError> {
    // the plant: a row of these tables written without the bit, which an older kit would
    // then open, and refuse every rewrite of
    if crate::beta_plant::planted("history-details-unstamped") {
        return Ok(());
    }
    super::features::stamp_feature(w, super::FEATURE_HISTORY_DETAILS)
}

/// The rows of versions `vids`, which go, in `w`.
pub(super) fn drop_in(w: &WriteTransaction, id: DocId, vids: &[u64]) -> Result<(), StoreError> {
    super::turns::remove_in(w, VERSION_AUTHORS, id, vids).map(|_| ())
}

/// The namers of any-file versions `vids`, which go or lost their names, in `w`.
pub(super) fn drop_blob_in(
    w: &WriteTransaction,
    id: DocId,
    vids: &[u64],
) -> Result<(), StoreError> {
    super::turns::remove_in(w, BLOB_VERSION_NAMERS, id, vids).map(|_| ())
}

/// The rows whose version is gone (an older kit dropped it) go, in `w`.
fn sweep(w: &WriteTransaction, id: DocId) -> Result<(), StoreError> {
    if !has_table(w, VERSION_AUTHORS.name())? {
        return Ok(());
    }
    let versions = w.open_table(VERSIONS)?;
    let mut t = w.open_table(VERSION_AUTHORS)?;
    let mut gone = Vec::new();
    for kv in t.range((id, 0)..=(id, u64::MAX))? {
        let vid = kv?.0.value().1;
        if versions.get((id, vid))?.is_none() {
            gone.push(vid);
        }
    }
    for vid in gone {
        t.remove((id, vid))?;
    }
    Ok(())
}

/// An erasure, in `w`: the person's one row takes the pseudonym. What else of them there is in
/// these tables is a number.
pub(super) fn rename_in(
    w: &WriteTransaction,
    id: DocId,
    pid: &str,
    ps: &str,
) -> Result<(), StoreError> {
    // the plant: the list keeps the person's id
    if crate::beta_plant::planted("version-people-keep-the-name") {
        return Ok(());
    }
    for (n, b) in rows_in(w, VERSION_PEOPLE, id)? {
        if dec_person(&b).is_ok_and(|p| p == pid) {
            w.open_table(VERSION_PEOPLE)?
                .insert((id, n), enc_person(ps).as_slice())?;
        }
    }
    Ok(())
}

/// Who gave which live version its name, in `w`: only where the row is that version's and the name
/// the one they gave.
pub(super) struct Namers {
    people: HashMap<u32, String>,
    rows: HashMap<VersionId, Row>,
}

impl Namers {
    pub(super) fn read(w: &WriteTransaction, id: DocId) -> Result<Self, StoreError> {
        Ok(Self::of(
            rows_in(w, VERSION_PEOPLE, id)?,
            rows_in(w, VERSION_AUTHORS, id)?,
        ))
    }

    fn of(people: Vec<(u64, Vec<u8>)>, rows: Vec<(u64, Vec<u8>)>) -> Self {
        Self {
            people: people_of(people),
            rows: rows
                .into_iter()
                .filter_map(|(vid, b)| Some((vid, dec_row(&b).ok()?)))
                .collect(),
        }
    }

    fn row(&self, vid: VersionId, v: &Version) -> Option<&Row> {
        self.rows
            .get(&vid)
            .filter(|r| (r.seq, r.at_ms) == (v.seq, v.at_ms))
    }

    /// Who named version `vid`, `v`.
    pub(super) fn of_version(&self, vid: VersionId, v: &Version) -> Option<&str> {
        let who = self.row(vid, v)?.namer?.of(v.name.as_deref())?;
        self.people.get(&who).map(String::as_str)
    }
}

fn people_of(rows: Vec<(u64, Vec<u8>)>) -> HashMap<u32, String> {
    rows.into_iter()
        .filter_map(|(n, b)| Some((u32::try_from(n).ok()?, dec_person(&b).ok()?)))
        .collect()
}

/// An erasure, in `w`: the names `pid` gave doc `id`'s any-file versions go (the versions stay).
/// Run before [`rename_in`]. Returns how many.
pub(super) fn forget_blob_names(
    w: &WriteTransaction,
    id: DocId,
    pid: &str,
) -> Result<u64, StoreError> {
    let people = people_of(rows_in(w, VERSION_PEOPLE, id)?);
    let mut gone = Vec::new();
    for (vid, b) in rows_in(w, BLOB_VERSION_NAMERS, id)? {
        let Ok(n) = dec_namer(&b) else { continue };
        let mut t = w.open_table(BLOB_VERSIONS)?;
        let ver = match t.get((id, vid))? {
            Some(v) => Some(blob::dec_version(v.value())?),
            None => None,
        };
        let Some(mut ver) = ver else { continue };
        let theirs = n
            .of(ver.name.as_deref())
            .and_then(|who| people.get(&who))
            .is_some_and(|p| p == pid);
        if theirs {
            ver.name = None;
            t.insert((id, vid), blob::enc_version(&ver).as_slice())?;
            gone.push(vid);
        }
    }
    drop_blob_in(w, id, &gone)?;
    Ok(gone.len() as u64)
}

/// Live versions `vids` lost their names: their rows forget who gave them, in `w`.
pub(super) fn forget_namers(
    w: &WriteTransaction,
    id: DocId,
    vids: &[VersionId],
) -> Result<(), StoreError> {
    if vids.is_empty() || !has_table(w, VERSION_AUTHORS.name())? {
        return Ok(());
    }
    let mut t = w.open_table(VERSION_AUTHORS)?;
    for vid in vids {
        let row = t.get((id, *vid))?.and_then(|b| dec_row(b.value()).ok());
        match row.filter(|r| r.roots.is_some()) {
            Some(r) => {
                let row = Row { namer: None, ..r };
                t.insert((id, *vid), enc_row(&row).as_slice())?;
            }
            None => {
                t.remove((id, *vid))?;
            }
        }
    }
    Ok(())
}

/// Whether the plant that keeps a removed person's names for versions is in place.
pub(super) fn names_kept() -> bool {
    crate::beta_plant::planted("erasure-keeps-names-given")
}

impl DocStore {
    /// How many of doc `id`'s versions, live and any-file ones, have a name nobody is known to
    /// have given: named before the kit kept it, or by an older kit.
    pub(crate) fn names_of_nobody(&self, id: DocId) -> Result<u64, StoreError> {
        let r = self.begin_read()?;
        let rows = |t| read_rows(&r, t, id);
        let namers = Namers::of(rows(VERSION_PEOPLE)?, rows(VERSION_AUTHORS)?);
        let mut n = 0;
        for (vid, b) in rows(VERSIONS)? {
            // one that can't be read is told apart (`NotReached::UnreadableVersions`)
            let Ok(v) = dec_version(&b) else {
                continue;
            };
            let told = v.name.is_none() || kits_name(&v) || namers.of_version(vid, &v).is_some();
            n += u64::from(!told);
        }
        let blobs: HashMap<u64, Namer> = rows(BLOB_VERSION_NAMERS)?
            .into_iter()
            .filter_map(|(vid, b)| Some((vid, dec_namer(&b).ok()?)))
            .collect();
        for (vid, b) in rows(BLOB_VERSIONS)? {
            // one that can't be read is counted with the tier-0 history the purge didn't reach
            // (`NotReached::Tier0History`); the plant reads it strictly, as before
            let v = match blob::dec_version(&b) {
                Ok(v) => v,
                Err(e) if crate::beta_plant::planted("names-read-kept-versions-strictly") => {
                    return Err(e);
                }
                Err(_) => continue,
            };
            let who = blobs.get(&vid).and_then(|x| x.of(v.name.as_deref()));
            let told = v.name.is_none() || who.is_some_and(|x| namers.people.contains_key(&x));
            n += u64::from(!told);
        }
        Ok(n)
    }

    /// Who named any-file version `vid`, if it is known.
    pub(crate) fn blob_namer(
        &self,
        id: DocId,
        vid: VersionId,
    ) -> Result<Option<String>, StoreError> {
        let r = self.begin_read()?;
        let Some(t) = super::turns::open_read(&r, BLOB_VERSION_NAMERS)? else {
            return Ok(None);
        };
        let Some(n) = t.get((id, vid))?.and_then(|b| dec_namer(b.value()).ok()) else {
            return Ok(None);
        };
        let mut people = people_of(read_rows(&r, VERSION_PEOPLE, id)?);
        let name = read_blob_name(&r, id, vid)?;
        Ok(n.of(name.as_deref()).and_then(|who| people.remove(&who)))
    }

    /// Who named live version `vid`, if it is known.
    pub(crate) fn version_namer(
        &self,
        id: DocId,
        vid: VersionId,
    ) -> Result<Option<String>, StoreError> {
        let v = self.version(id, vid)?;
        let r = self.begin_read()?;
        let namers = Namers::of(
            read_rows(&r, VERSION_PEOPLE, id)?,
            read_rows(&r, VERSION_AUTHORS, id)?,
        );
        Ok(namers.of_version(vid, &v).map(str::to_owned))
    }

    /// The bytes of each live version's row, by version: they count toward the bytes a doc's
    /// versions may take.
    pub(super) fn version_author_bytes(&self, id: DocId) -> Result<HashMap<u64, u64>, StoreError> {
        let r = self.begin_read()?;
        let rows = read_rows(&r, VERSION_AUTHORS, id)?;
        Ok(rows.into_iter().map(|(v, b)| (v, b.len() as u64)).collect())
    }

    /// Who wrote live version `vid`, in the coordinates it was cut in; `None` when its row can't
    /// tell (an older kit's version, or one from before these rows).
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn version_authors(
        &self,
        id: DocId,
        vid: VersionId,
    ) -> Result<Option<Authors>, StoreError> {
        let v = self.version(id, vid)?;
        let r = self.begin_read()?;
        let namers = Namers::of(
            read_rows(&r, VERSION_PEOPLE, id)?,
            read_rows(&r, VERSION_AUTHORS, id)?,
        );
        if let Some(roots) = namers.row(vid, &v).and_then(|r| r.roots.as_ref()) {
            let mut out = Authors::default();
            for runs in roots {
                out.root();
                for (len, who) in runs {
                    out.push(*len, namers.people.get(who).map(String::as_str));
                }
            }
            return Ok(Some(out));
        }
        let one = v
            .authors
            .first()
            .filter(|_| v.reason == VersionReason::Import);
        Ok(one.map(|who| Authors::all(&v.content, who)))
    }

    /// [`DocStore::version_authors`] of each of `versions` (doc `id`'s, as read with their
    /// contents), the rows read once.
    pub(crate) fn versions_authors(
        &self,
        id: DocId,
        versions: &[(VersionId, &Version)],
    ) -> Result<HashMap<VersionId, Authors>, StoreError> {
        let r = self.begin_read()?;
        let namers = Namers::of(
            read_rows(&r, VERSION_PEOPLE, id)?,
            read_rows(&r, VERSION_AUTHORS, id)?,
        );
        let mut out = HashMap::new();
        for &(vid, v) in versions {
            if let Some(roots) = namers.row(vid, v).and_then(|r| r.roots.as_ref()) {
                let mut a = Authors::default();
                for runs in roots {
                    a.root();
                    for (len, who) in runs {
                        a.push(*len, namers.people.get(who).map(String::as_str));
                    }
                }
                out.insert(vid, a);
            } else if v.reason == VersionReason::Import {
                if let Some(who) = v.authors.first() {
                    out.insert(vid, Authors::all(&v.content, who));
                }
            }
        }
        Ok(out)
    }
}

fn read_rows(
    r: &super::Rtx<'_>,
    table: TableDefinition<'static, (u64, u64), &'static [u8]>,
    id: DocId,
) -> Result<Vec<(u64, Vec<u8>)>, StoreError> {
    let Some(t) = super::turns::open_read(r, table)? else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for kv in t.range((id, 0)..=(id, u64::MAX))? {
        let (k, v) = kv?;
        out.push((k.value().1, v.value().to_vec()));
    }
    Ok(out)
}

fn read_blob_name(
    r: &super::Rtx<'_>,
    id: DocId,
    vid: VersionId,
) -> Result<Option<String>, StoreError> {
    let Some(t) = super::turns::open_read(r, BLOB_VERSIONS)? else {
        return Ok(None);
    };
    let v = t.get((id, vid))?;
    let v = v.map(|b| blob::dec_version(b.value())).transpose()?;
    Ok(v.and_then(|v| v.name))
}

#[cfg(test)]
impl DocStore {
    /// Tests only: `pid`'s writers are nobody's, and each change of `theirs` somebody else's: what
    /// several people leave who wrote under one writer.
    pub(crate) fn share_writer_for_tests(&self, id: DocId, pid: &str, theirs: &[(Seq, &str)]) {
        use super::history::{dec_change, enc_change, CHANGES};
        let w = self.begin_write(crate::store::KIT).unwrap();
        {
            let mut t = w.open_table(super::CLIENTS).unwrap();
            let rows = t.range((id, 0)..=(id, u64::MAX)).unwrap();
            let rows = rows.map(|kv| kv.unwrap());
            let hers = rows.filter(|(_, v)| v.value() == pid);
            let hers: Vec<u64> = hers.map(|(k, _)| k.value().1).collect();
            assert!(!hers.is_empty(), "control: a writer of {pid}'s");
            // and their person-writer rows: a session that loads the doc writes the owner row
            // of each person writer it has back (`put_person_writers_in`)
            let mut kinds = w.open_table(super::CLIENT_KINDS).unwrap();
            for c in hers {
                t.remove((id, c)).unwrap();
                kinds.remove((id, c)).unwrap();
            }
            let mut t = w.open_table(CHANGES).unwrap();
            for (seq, who) in theirs {
                let b = t.get((id, *seq)).unwrap().unwrap().value().to_vec();
                let (mut info, shape) = dec_change(*seq, &b, true).unwrap();
                info.author = (*who).to_owned();
                t.insert((id, *seq), enc_change(&info, &shape).as_slice())
                    .unwrap();
            }
        }
        w.commit().unwrap();
    }

    /// Tests only: version `vid` named as a kit without these tables names one.
    pub(crate) fn name_as_an_older_kit(&self, id: DocId, vid: VersionId, name: &str) {
        let w = self.begin_write(crate::store::KIT).unwrap();
        super::names::set_name_in(&mut w.open_table(VERSIONS).unwrap(), id, vid, Some(name))
            .unwrap();
        w.commit().unwrap();
    }

    /// Tests only: how many bytes version `vid`'s row takes.
    pub(crate) fn version_author_row_for_tests(&self, id: DocId, vid: VersionId) -> u64 {
        self.version_author_bytes(id).unwrap()[&vid]
    }

    /// Tests only: which of the history details' four tables the store's file holds, sorted.
    pub(crate) fn history_detail_tables_for_tests(&self) -> Vec<String> {
        let four = [
            VERSION_PEOPLE.name(),
            VERSION_AUTHORS.name(),
            BLOB_VERSION_NAMERS.name(),
            super::step_windows::STEP_WINDOWS.name(),
        ];
        let r = self.begin_read().unwrap();
        let all = r.list_tables().unwrap().map(|t| t.name().to_owned());
        let mut out: Vec<String> = all.filter(|n| four.contains(&n.as_str())).collect();
        out.sort();
        out
    }

    /// Tests only: whether version `vid` has a row.
    pub(crate) fn has_version_author_row_for_tests(&self, id: DocId, vid: VersionId) -> bool {
        self.version_author_bytes(id).unwrap().contains_key(&vid)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{meta, TmpDir};
    use super::super::thin::{Order, Retention};
    use super::*;

    fn version(seq: Seq, at_ms: u64, text: &str) -> Version {
        Version {
            seq,
            at_ms,
            reason: VersionReason::Idle,
            name: None,
            authors: vec!["ann".into()],
            content: vec![("source".into(), Neutral::Text(text.into()))],
            codec: None,
        }
    }

    /// `v` with its halves by `a` and `b`, taking turns every `step` bytes.
    fn turns(v: Version, step: usize, a: &str, b: &str) -> Cut {
        let mut who = Authors::default();
        who.root();
        let len = length(&v.content[0].1) as usize;
        for at in (0..len).step_by(step) {
            let p = if (at / step) % 2 == 0 { a } else { b };
            who.push(step.min(len - at) as u64, Some(p));
        }
        Cut {
            version: v,
            authors: Some(who),
            named_by: None,
        }
    }

    fn rows(s: &DocStore, id: DocId) -> Vec<u64> {
        let r = s.begin_read().unwrap();
        let v = read_rows(&r, VERSION_AUTHORS, id).unwrap();
        v.into_iter().map(|(vid, _)| vid).collect()
    }

    /// Every record back as it was, and a row of another layout or a cut one is none.
    #[test]
    fn a_row_round_trips_and_another_layout_reads_as_none() {
        let namer = Namer::new(300, "the draft");
        for x in [
            Row::default(),
            Row {
                seq: 9,
                at_ms: 1 << 41,
                namer: Some(namer),
                roots: None,
            },
            Row {
                seq: 9,
                at_ms: 1,
                namer: Some(namer),
                roots: Some(vec![vec![(1 << 33, 1), (5, 0), (127, 128)], vec![]]),
            },
        ] {
            let b = enc_row(&x);
            assert_eq!(dec_row(&b), Ok(x));
            let mut later = b.clone();
            later[0] = 2;
            assert!(dec_row(&later).is_err(), "row: a later layout");
            for n in 0..b.len() {
                assert!(dec_row(&b[..n]).is_err(), "row: cut at {n}");
            }
        }
        assert_eq!(dec_namer(&enc_namer(&namer)), Ok(namer));
        assert_eq!(dec_person(&enc_person("ann")), Ok("ann".to_owned()));
        // a number has one writing, and fits
        let mut far = vec![RECORD_VERSION];
        far.extend([0xff; 9]);
        far.push(2);
        far.extend([0; 8]);
        assert!(dec_namer(&far).is_err(), "row: past 64 bits");
        let long = [&[RECORD_VERSION, 0x81, 0][..], &[0; 8]].concat();
        assert!(dec_namer(&long).is_err(), "row: a longer writing of 1");
    }

    /// An older kit drops the last version and gives its id to the next: the row is the first
    /// one's, and says nothing of the second. The next version cut here takes away the rows whose
    /// version is gone.
    #[test]
    fn a_row_is_for_its_version_and_not_for_the_id() {
        let d = TmpDir::new("version-authors-reused");
        let s = opened(&d, true);
        let id = s.create(&meta("a.md")).unwrap();
        let cut = |at| turns(version(3, at, "one two "), 4, "ann", "bea");
        let a = s.put_cut(id, cut(10), crate::store::KIT).unwrap();
        let b = s.put_cut(id, cut(20), crate::store::KIT).unwrap();
        let two = vec![vec![(4, Some("ann")), (4, Some("bea"))]];
        let who = |vid| s.version_authors(id, vid).unwrap();
        assert_eq!(who(b).unwrap().runs(), two, "control: told");
        // an older kit: both go, and the first id comes back
        let w = s.begin_write(crate::store::KIT).unwrap();
        {
            let mut t = w.open_table(VERSIONS).unwrap();
            t.remove((id, a)).unwrap();
            t.remove((id, b)).unwrap();
            let v = super::super::enc_version(&version(3, 30, "one two "));
            t.insert((id, a), v.as_slice()).unwrap();
        }
        w.commit().unwrap();
        assert_eq!(who(a), None, "row: another version under the same id");
        assert_eq!(rows(&s, id), [a, b], "control: both rows are there");
        let c = s.put_cut(id, cut(40), crate::store::KIT).unwrap();
        assert_eq!(c, b, "control: the next id");
        assert_eq!(who(c).unwrap().runs(), two, "row: the new one's own");
        s.delete_version(id, c).unwrap();
        assert_eq!(rows(&s, id), [a], "row: a version's row goes with it");
    }

    /// The rows take their part of the bytes a doc's versions may have: versions that fit alone go
    /// when their authors don't.
    #[test]
    fn the_authors_count_toward_a_docs_version_bytes() {
        let text = "x".repeat(4_000);
        let left = |step: usize| {
            let d = TmpDir::new(&format!("version-authors-bytes-{step}"));
            let s = opened(&d, true);
            let id = s.create(&meta("a.md")).unwrap();
            for n in 1..=4 {
                let v = version(n, n * 1_000, &text);
                s.put_cut(id, turns(v, step, "ann", "bea"), crate::store::KIT)
                    .unwrap();
            }
            let r = Retention {
                keep_all_ms: u64::MAX,
                hourly_until_ms: u64::MAX,
                max_count: 100,
                max_bytes: 20_000,
                order: Order::OldestFirst,
            };
            s.thin_versions(id, 10_000, &r, &Default::default(), crate::store::KIT)
                .unwrap();
            let kept = s.version_infos(id).unwrap().len();
            assert_eq!(rows(&s, id).len(), kept, "row: the rows went with them");
            kept
        };
        assert_eq!(left(4_000), 4, "row: one run each: all fit");
        // (retention keeps the newest whatever its size: fewer go along with it)
        let many = left(1);
        assert!(many < 4, "row: 4,000 runs each: not all fit ({many} kept)");
    }

    /// A store opened with the history details as `on` says.
    fn opened(d: &TmpDir, on: bool) -> DocStore {
        let settings = super::super::StoreSettings::DEFAULT.with_history_details(on);
        DocStore::open_with(d.db(), settings).unwrap()
    }

    /// Whether the store has the history details' bit.
    fn has_bit(s: &DocStore) -> bool {
        s.required_features().unwrap() & super::super::FEATURE_HISTORY_DETAILS != 0
    }

    /// The history details off (the default): a version cut with its authors, one cut with who
    /// named it and one named by a person afterwards write none of the tables and no bit; the
    /// store reads them as versions nobody is known to have written or named.
    #[test]
    fn with_the_history_details_off_no_row_and_no_bit() {
        let kit = crate::store::KIT;
        let d = TmpDir::new("history-details-off");
        let s = DocStore::open(d.db()).unwrap();
        assert!(!s.keeps_history_details(), "control: off by default");
        let id = s.create(&meta("a.md")).unwrap();
        let a = s.put_cut(id, turns(version(3, 10, "one two "), 4, "ann", "bea"), kit);
        let a = a.unwrap();
        let mut named = turns(version(3, 20, "one two "), 4, "ann", "bea");
        named.version.name = Some("ann's".into());
        named.named_by = Some("ann".into());
        let b = s.put_cut(id, named, kit).unwrap();
        let by = super::super::Namer::Person;
        s.set_version_name(id, a, Some("later"), by, Some("bea"), kit)
            .unwrap();
        assert_eq!(s.version_authors(id, a).unwrap(), None, "row: no authors");
        assert_eq!(s.version_namer(id, a).unwrap(), None, "row: no namer");
        assert_eq!(s.version_namer(id, b).unwrap(), None, "row: none cut");
        assert_eq!(s.names_of_nobody(id).unwrap(), 2, "row: both nobody's");
        let none: [&str; 0] = [];
        assert_eq!(s.history_detail_tables_for_tests(), none, "row: no table");
        assert!(!has_bit(&s), "row: no bit");
    }

    /// On: nothing known writes no row and no bit; the first row stamps
    /// [`super::super::FEATURE_HISTORY_DETAILS`] in its own transaction, which this build names
    /// and every kit before it refuses at open as "bit 4"; a store with the bit keeps them when
    /// opened with the details off. The plant `history-details-unstamped` fails it at "stamped".
    #[test]
    fn the_first_row_stamps_the_bit_and_the_bit_keeps_them() {
        use super::super::features::{feature_names, unknown_features_message};
        let kit = crate::store::KIT;
        let d = TmpDir::new("history-details-on");
        let s = opened(&d, true);
        assert!(s.keeps_history_details(), "control: on");
        let id = s.create(&meta("a.md")).unwrap();
        s.put_cut(id, Cut::from(version(3, 10, "one two ")), kit)
            .unwrap();
        assert!(!has_bit(&s), "row: nothing known: no bit");
        let none: [&str; 0] = [];
        assert_eq!(s.history_detail_tables_for_tests(), none, "row: no table");
        let a = s.put_cut(id, turns(version(3, 20, "one two "), 4, "ann", "bea"), kit);
        let a = a.unwrap();
        assert!(has_bit(&s), "row: stamped by the first row");
        assert_eq!(
            s.history_detail_tables_for_tests(),
            ["version_authors", "version_people"],
            "control: its tables"
        );
        let two = vec![vec![(4, Some("ann")), (4, Some("bea"))]];
        assert_eq!(s.version_authors(id, a).unwrap().unwrap().runs(), two);
        // a kit that knows bits 0 to 3 doesn't know it; this build names it
        let word = s.required_features().unwrap();
        assert_eq!(word & !0b1111, 1 << 4, "row: unknown to an older kit");
        assert_eq!(feature_names(1 << 4), ["history details"], "row: its name");
        let said = unknown_features_message(8, 1 << 4);
        assert!(said.contains("history details"), "row: {said}");
        drop(s);
        // opened again with the details off: the bit keeps them
        let s = opened(&d, false);
        assert!(s.keeps_history_details(), "row: the bit keeps them on");
        assert!(s.settings().history_details(), "row: the settings say so");
        let b = s.put_cut(id, turns(version(3, 30, "one two "), 4, "bea", "ann"), kit);
        let b = b.unwrap();
        assert!(s.version_authors(id, b).unwrap().is_some(), "row: kept");
    }
}
