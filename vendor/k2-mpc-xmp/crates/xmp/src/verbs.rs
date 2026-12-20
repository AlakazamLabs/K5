//! The agent's verbs: their definitions as data for the kit's registry ([`VERBS`],
//! [`registry`]), the photo filter, and the edits they make ([`edit()`]).
//!
//! The host (K2) wires the command line: it names photos, fans a verb out over them (one
//! edit per sidecar, under one request, reported per photo; not atomic across photos) and
//! writes each result through the kit. Here is what a verb means for one sidecar, or one
//! JPEG's XMP ([`crate::file`]: the same units, keys and versions). A file on disk can be
//! edited in place with [`edit_file`], written atomically; a DNG, TIFF or raw file is never
//! written into ("writes into DNG files are not allowed; use the sidecar").
//!
//! **Edits are guarded per unit.** A verb carries `--if-version` for the units it read
//! ([`Guard`]: [`crate::model::Model::version`]); a unit that moved since is refused
//! ([`VerbRefused::Stale`]), never overwritten. A relative develop change ("exposure +0.3")
//! resolves against the value the agent read and carries that unit's guard.
//!
//! **Develop writes are narrow** ([`crate::develop`]): named controls, range-checked, on a
//! known process version, never on settings marked already applied. Masks, profiles, the
//! process version and every other field are refused: they are carried.

use k2_mpc_base::parity::{FileVerb, Registry, RegistryError, VerbKind};
use k2_mpc_base::tools::exit::{NO, NOT_FOUND, OK, USAGE};

use crate::index::develop_summary;
use crate::model::Model;
use crate::xmp::NS_CRS;

/// The person actions the verbs serve (the host's parity rows, by name).
pub const ROWS: &[&str] = &[
    "browse photos",
    "inspect a photo",
    "rate a photo",
    "reject a photo",
    "label a photo",
    "keyword a photo",
    "title a photo",
    "caption a photo",
    "develop a photo",
    "crop a photo",
    "resolve a clash",
];

const R: VerbKind = VerbKind::Read;
const E: VerbKind = VerbKind::Edit;
const READ: &[u8] = &[OK, USAGE, NOT_FOUND];
const EDIT: &[u8] = &[OK, NO, USAGE, NOT_FOUND];

/// Every verb, as data for [`Registry::for_file`]. Photos are named by index key (`@ph:…`)
/// or path; `--if-version` takes `UNIT=VERSION` and repeats.
pub const VERBS: &[FileVerb] = &[
    FileVerb::new(
        "photo list",
        R,
        "[--where rating>=N|rating<=N|rating=N|label=L|keyword=K|flag=reject|edited=yes|no]... \
         [--json] (rows: path, rating, label, keywords, develop, conflicts)",
        READ,
        &["browse photos"],
    ),
    FileVerb::new(
        "photo show",
        R,
        "PHOTO... [--json] (every understood unit with its version; carried namespaces by URI \
         only, values withheld)",
        READ,
        &["inspect a photo"],
    ),
    FileVerb::new(
        "rating set",
        E,
        "PHOTO... N (0 to 5) [--if-version V]",
        EDIT,
        &["rate a photo"],
    ),
    FileVerb::new(
        "flag set",
        E,
        "PHOTO... reject|none (reject is rating -1; none clears a reject to unrated) \
         [--if-version V]",
        EDIT,
        &["reject a photo"],
    ),
    FileVerb::new(
        "label set",
        E,
        "PHOTO... LABEL|--none (the label text as written; the app's names are its own) \
         [--if-version V]",
        EDIT,
        &["label a photo"],
    ),
    FileVerb::new(
        "keyword add",
        E,
        "PHOTO... KEYWORD [--parent A|B] (dc:subject and the hierarchical path, in step)",
        EDIT,
        &["keyword a photo"],
    ),
    FileVerb::new(
        "keyword remove",
        E,
        "PHOTO... KEYWORD (and every hierarchical path ending in it)",
        EDIT,
        &["keyword a photo"],
    ),
    FileVerb::new(
        "title set",
        E,
        "PHOTO... TEXT [--lang L (default x-default)] [--if-version V]",
        EDIT,
        &["title a photo"],
    ),
    FileVerb::new(
        "caption set",
        E,
        "PHOTO... TEXT [--lang L (default x-default)] [--if-version V]",
        EDIT,
        &["caption a photo"],
    ),
    FileVerb::new(
        "develop set",
        E,
        "PHOTO... CONTROL=VALUE... [--relative (CONTROL=+N|-N)] [--if-version CONTROL=V]... \
         (controls: exposure contrast highlights shadows whites blacks texture clarity dehaze \
         vibrance saturation temperature tint)",
        EDIT,
        &["develop a photo"],
    ),
    FileVerb::new(
        "crop set",
        E,
        "PHOTO... --rect TOP,LEFT,BOTTOM,RIGHT (fractions) [--angle DEG] [--if-version V]",
        EDIT,
        &["crop a photo"],
    ),
    FileVerb::new(
        "conflicts list",
        R,
        "[PHOTO...] [--json] (each held clash: id, unit, base, person's, agent's)",
        READ,
        &["resolve a clash"],
    ),
    FileVerb::new(
        "conflict take",
        E,
        "ID --agent|--person (the agent's value is written only if the file still holds the \
         person's)",
        EDIT,
        &["resolve a clash"],
    ),
];

/// The verbs as the kit's file-verb registry.
pub fn registry() -> Result<Registry, RegistryError> {
    Registry::for_file(VERBS)
}

/// A comparison in a filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cmp {
    Eq,
    AtLeast,
    AtMost,
}

/// One `--where` condition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cond {
    Rating(Cmp, i64),
    Label(String),
    Keyword(String),
    /// Rejected (`flag=reject`).
    Rejected,
    /// Has develop settings among the controls (`edited=yes`), or none (`edited=no`).
    Edited(bool),
}

/// Why a `--where` condition can't be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("not a condition: use rating>=N, rating<=N, rating=N, label=L, keyword=K, flag=reject or edited=yes|no")]
pub struct BadCond;

impl Cond {
    /// One condition: `rating>=3`, `label=Red`, `keyword=sea`, `flag=reject`, `edited=yes`.
    pub fn parse(s: &str) -> Result<Cond, BadCond> {
        let num = |v: &str| v.trim().parse::<i64>().map_err(|_| BadCond);
        if let Some(v) = s.strip_prefix("rating>=") {
            return Ok(Cond::Rating(Cmp::AtLeast, num(v)?));
        }
        if let Some(v) = s.strip_prefix("rating<=") {
            return Ok(Cond::Rating(Cmp::AtMost, num(v)?));
        }
        if let Some(v) = s.strip_prefix("rating=") {
            return Ok(Cond::Rating(Cmp::Eq, num(v)?));
        }
        if let Some(v) = s.strip_prefix("label=") {
            return Ok(Cond::Label(v.to_owned()));
        }
        if let Some(v) = s.strip_prefix("keyword=") {
            return (!v.is_empty())
                .then(|| Cond::Keyword(v.to_owned()))
                .ok_or(BadCond);
        }
        match s {
            "flag=reject" => Ok(Cond::Rejected),
            "edited=yes" => Ok(Cond::Edited(true)),
            "edited=no" => Ok(Cond::Edited(false)),
            _ => Err(BadCond),
        }
    }

    /// Whether the photo `m` meets it. An unrated photo is rating 0.
    pub fn holds(&self, m: &Model) -> bool {
        let rating = m.rating().unwrap_or(0);
        match self {
            Cond::Rating(Cmp::Eq, n) => rating == *n,
            Cond::Rating(Cmp::AtLeast, n) => rating >= *n,
            Cond::Rating(Cmp::AtMost, n) => rating <= *n,
            Cond::Label(l) => m.label() == Some(l.as_str()),
            Cond::Keyword(k) => m.keywords().contains(&k.as_str()),
            Cond::Rejected => rating == -1,
            Cond::Edited(want) => !develop_summary(m).is_empty() == *want,
        }
    }
}

/// Whether `m` meets every condition (none: every photo).
pub fn matches(conds: &[Cond], m: &Model) -> bool {
    conds.iter().all(|c| c.holds(m))
}

/// Whether `m` has any develop setting at all (a `crs:` unit).
pub fn has_develop(m: &Model) -> bool {
    m.units.keys().any(|k| k.ns == NS_CRS)
}

pub use edit::{edit, edit_file, Amount, Flag, Guard, Op, VerbRefused};

mod edit {
    use std::path::Path;

    use crate::develop::{self, spell};
    use crate::file::{writable, write_atomic, write_target, FileError, XmpFile};
    use crate::model::{Key, Model, Unit};
    use crate::xmp::{Limits, NS_CRS, NS_DC, NS_LR, NS_XMP};

    /// Rejected or not.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Flag {
        /// Rating -1.
        Reject,
        /// A rejected photo back to unrated; any other rating stays.
        None,
    }

    /// A develop value: absolute, or relative to the value the agent read.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub enum Amount {
        To(f64),
        By(f64),
    }

    /// One verb's edit on one sidecar.
    #[derive(Debug, Clone, PartialEq)]
    pub enum Op {
        Rating(i64),
        Flag(Flag),
        /// `None` removes the label.
        Label(Option<String>),
        KeywordAdd {
            keyword: String,
            /// A hierarchy above it, `a|b`.
            parent: Option<String>,
        },
        KeywordRemove {
            keyword: String,
        },
        Title {
            lang: String,
            text: String,
        },
        Caption {
            lang: String,
            text: String,
        },
        /// Controls by name ([`develop::CONTROLS`]).
        Develop(Vec<(String, Amount)>),
        /// Fractions of the image; the angle in degrees.
        Crop {
            top: f64,
            left: f64,
            bottom: f64,
            right: f64,
            angle: Option<f64>,
        },
    }

    /// `--if-version`: the unit must still be at this version ([`Model::version`]).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Guard {
        pub key: Key,
        pub version: String,
    }

    /// Why a verb wrote nothing. Fixed text, with names the verb was given.
    #[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
    #[non_exhaustive]
    pub enum VerbRefused {
        #[error("{0} is out of range")]
        Range(&'static str),
        #[error("no such develop control: {0}")]
        UnknownControl(String),
        /// The packet's process version is absent or not one the develop table describes:
        /// its fields are read, never written.
        #[error("the develop settings' process version is unknown: read only")]
        ProcessVersion,
        #[error("the develop settings are already applied to the pixels: read only")]
        AlreadyApplied,
        /// A relative change to a control the photo doesn't set.
        #[error("{0} has no value to change by")]
        NoValue(String),
        #[error("an empty or malformed {0}")]
        Bad(&'static str),
        /// `--if-version` didn't match: the unit moved since the agent read it.
        #[error("{0} changed since it was read")]
        Stale(String),
        #[error("the file's XMP can't be read: {0}")]
        Read(FileError),
        /// Not written: a DNG or TIFF ([`FileError::Dng`]), a property in a JPEG's Extended
        /// XMP, a packet too big for a JPEG segment, or the read-back check.
        #[error("the file can't be written: {0}")]
        Write(FileError),
        /// The file on disk can't be read or written ([`edit_file`]); it is as it was.
        #[error("the file can't be read or written: {0:?}")]
        Io(std::io::ErrorKind),
    }

    impl VerbRefused {
        /// The verb's exit code (the kit's table): a stale guard is the tool's "no", every
        /// other refusal is usage.
        pub fn exit(&self) -> u8 {
            use k2_mpc_base::tools::exit::{NO, USAGE};
            match self {
                VerbRefused::Stale(_) => NO,
                _ => USAGE,
            }
        }
    }

    fn text_ok(s: &str) -> bool {
        !s.is_empty()
            && !s
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\t' | '\n'))
    }

    fn set(m: &mut Model, k: Key, v: String) {
        m.units.insert(k, Unit::Text(v));
    }

    /// Apply `ops` to `bytes` (a sidecar, or a JPEG's XMP), after checking `guards` against
    /// it. Every unit the ops don't name stays byte-exact, and so does every byte of a JPEG
    /// outside its XMP segment; the result is read back and checked. A DNG or TIFF is refused
    /// ([`FileError::Dng`]).
    pub fn edit(
        bytes: &[u8],
        ops: &[Op],
        guards: &[Guard],
        limits: &Limits,
    ) -> Result<Vec<u8>, VerbRefused> {
        writable(bytes).map_err(VerbRefused::Write)?;
        let f = XmpFile::read(bytes, limits).map_err(VerbRefused::Read)?;
        edit_read(&f, ops, guards, limits)
    }

    fn edit_read(
        f: &XmpFile<'_>,
        ops: &[Op],
        guards: &[Guard],
        limits: &Limits,
    ) -> Result<Vec<u8>, VerbRefused> {
        let now = f.model();
        for g in guards {
            if now.version(&g.key) != g.version {
                return Err(VerbRefused::Stale(g.key.to_string()));
            }
        }
        let mut want = now.clone();
        for op in ops {
            apply(&now, &mut want, op)?;
        }
        f.write_model(&now, &want, limits)
            .map_err(VerbRefused::Write)
    }

    /// [`edit`] on a file on disk, written back atomically when it changes
    /// ([`crate::file::write_atomic`]: a temporary file beside it, then a rename). The file
    /// must be a sidecar (`.xmp`) or a JPEG (`.jpg`, `.jpeg`, `.jpe`), and its content must
    /// say the same: a DNG, a TIFF or any raw file is refused before it is read
    /// ([`FileError::Dng`]), anything else [`FileError::NotWritable`]. On any refusal or
    /// failure the file is as it was. Returns whether it was written.
    pub fn edit_file(
        path: &Path,
        ops: &[Op],
        guards: &[Guard],
        limits: &Limits,
    ) -> Result<bool, VerbRefused> {
        let holder = write_target(path).map_err(VerbRefused::Write)?;
        let bytes = std::fs::read(path).map_err(|e| VerbRefused::Io(e.kind()))?;
        writable(&bytes).map_err(VerbRefused::Write)?;
        let f = XmpFile::read(&bytes, limits).map_err(VerbRefused::Read)?;
        if f.holder() != holder {
            return Err(VerbRefused::Write(FileError::NotWritable));
        }
        let out = edit_read(&f, ops, guards, limits)?;
        if out == bytes {
            return Ok(false);
        }
        write_atomic(path, &out).map_err(|e| VerbRefused::Io(e.kind()))?;
        Ok(true)
    }

    fn develop_ok(now: &Model) -> Result<(), VerbRefused> {
        if now.already_applied() {
            return Err(VerbRefused::AlreadyApplied);
        }
        match now.process_version() {
            Some(pv) if develop::PROCESS_VERSIONS.contains(&pv) => Ok(()),
            _ => Err(VerbRefused::ProcessVersion),
        }
    }

    fn apply(now: &Model, want: &mut Model, op: &Op) -> Result<(), VerbRefused> {
        match op {
            Op::Rating(n) => {
                if !(0..=5).contains(n) {
                    return Err(VerbRefused::Range("rating"));
                }
                set(want, Key::prop(NS_XMP, "Rating"), n.to_string());
            }
            Op::Flag(Flag::Reject) => set(want, Key::prop(NS_XMP, "Rating"), "-1".into()),
            Op::Flag(Flag::None) => {
                if want.rating() == Some(-1) {
                    set(want, Key::prop(NS_XMP, "Rating"), "0".into());
                }
            }
            Op::Label(Some(l)) => {
                if !text_ok(l) || l.contains('\n') {
                    return Err(VerbRefused::Bad("label"));
                }
                set(want, Key::prop(NS_XMP, "Label"), l.clone());
            }
            Op::Label(None) => {
                want.units.remove(&Key::prop(NS_XMP, "Label"));
            }
            Op::KeywordAdd { keyword, parent } => {
                if !text_ok(keyword) || keyword.contains('|') || keyword.contains('\n') {
                    return Err(VerbRefused::Bad("keyword"));
                }
                want.units
                    .insert(Key::member(NS_DC, "subject", keyword), Unit::Present);
                let has_paths = !want.members(NS_LR, "hierarchicalSubject").is_empty();
                let path = match parent {
                    Some(p) => {
                        if !text_ok(p) || p.split('|').any(str::is_empty) || p.contains('\n') {
                            return Err(VerbRefused::Bad("parent"));
                        }
                        Some(format!("{p}|{keyword}"))
                    }
                    // keep the hierarchy in step when the photo has one
                    None if has_paths => Some(keyword.clone()),
                    None => None,
                };
                if let Some(path) = path {
                    want.units.insert(
                        Key::member(NS_LR, "hierarchicalSubject", &path),
                        Unit::Present,
                    );
                }
            }
            Op::KeywordRemove { keyword } => {
                want.units.remove(&Key::member(NS_DC, "subject", keyword));
                let paths: Vec<String> = want
                    .members(NS_LR, "hierarchicalSubject")
                    .into_iter()
                    .filter(|p| p.rsplit('|').next() == Some(keyword.as_str()))
                    .map(str::to_owned)
                    .collect();
                for p in paths {
                    want.units
                        .remove(&Key::member(NS_LR, "hierarchicalSubject", &p));
                }
            }
            Op::Title { lang, text } | Op::Caption { lang, text } => {
                if lang.is_empty()
                    || !text_ok(lang)
                    || text
                        .chars()
                        .any(|c| c.is_control() && !matches!(c, '\t' | '\n'))
                {
                    return Err(VerbRefused::Bad("language or text"));
                }
                let name = if matches!(op, Op::Title { .. }) {
                    "title"
                } else {
                    "description"
                };
                set(want, Key::lang(NS_DC, name, lang), text.clone());
            }
            Op::Develop(sets) => {
                develop_ok(now)?;
                if sets.is_empty() {
                    return Err(VerbRefused::Bad("develop setting"));
                }
                for (name, amount) in sets {
                    let c = develop::control(name)
                        .filter(|c| !c.name.starts_with("crop_"))
                        .ok_or_else(|| VerbRefused::UnknownControl(name.clone()))?;
                    let v = match amount {
                        Amount::To(v) => *v,
                        Amount::By(d) => {
                            let cur = now
                                .text(NS_CRS, c.field)
                                .and_then(develop::number)
                                .ok_or_else(|| VerbRefused::NoValue(name.clone()))?;
                            cur + d
                        }
                    };
                    let s = spell(c, v).ok_or(VerbRefused::Range(c.name))?;
                    set(want, Key::prop(NS_CRS, c.field), s);
                    if matches!(c.name, "temperature" | "tint") {
                        set(want, Key::prop(NS_CRS, "WhiteBalance"), "Custom".into());
                    }
                }
            }
            Op::Crop {
                top,
                left,
                bottom,
                right,
                angle,
            } => {
                develop_ok(now)?;
                if !(top < bottom && left < right) {
                    return Err(VerbRefused::Range("crop"));
                }
                for (n, v) in [
                    ("crop_top", *top),
                    ("crop_left", *left),
                    ("crop_bottom", *bottom),
                    ("crop_right", *right),
                ] {
                    let c = develop::control(n).ok_or(VerbRefused::Range("crop"))?;
                    let s = spell(c, v).ok_or(VerbRefused::Range("crop"))?;
                    set(want, Key::prop(NS_CRS, c.field), s);
                }
                if let Some(a) = angle {
                    let c =
                        develop::control("crop_angle").ok_or(VerbRefused::Range("crop angle"))?;
                    let s = spell(c, *a).ok_or(VerbRefused::Range("crop angle"))?;
                    set(want, Key::prop(NS_CRS, c.field), s);
                }
                set(want, Key::prop(NS_CRS, "HasCrop"), "True".into());
            }
        }
        Ok(())
    }
}
