//! Reads and writes XMP sidecars: the photo-metadata pack for the multiplayer kit.
//!
//! A person in their photo app and agents through verbs rate, keyword, caption and adjust the
//! same photos at once. Each photo's XMP sidecar is the shared document, merged per property.
//!
//! - [`xmp`]: our own XMP reader on `roxmltree`, and a writer that patches the original text,
//!   so untouched bytes stay exactly as they were.
//! - [`jpeg`]: our own JPEG segment walker: the standard and Extended XMP a JPEG holds in its
//!   APP1 segments, and a writer that replaces only the XMP segment.
//! - [`file`](mod@file): a photo's XMP as a sidecar or a JPEG holds it, read into one model and
//!   written back (atomically, on disk); DNG, TIFF and raw files are never written into.
//! - [`model`]: a packet as units keyed by (namespace URI, property path): keywords as a set,
//!   each language of a caption apart, the develop fields of [`develop`] as units or coupled
//!   groups, everything else carried; the photo's fingerprint; the kit Map it maps onto.
//! - [`index`]: sidecars in the kit's structure index (a photo, its keywords, develop units
//!   and carried namespaces), a folder of sidecars as photos, and pairing images with
//!   sidecars; [`pack::XmpPack`] is the kit's `BlobPack` for a sidecar.
//! - [`merge`]: the three-way merge of an app's save, per unit, against the app's own
//!   previous save, the base the kit elects from its facts (never a file's content); a clash
//!   keeps both whole files (the kit's conflict copy).
//! - [`verbs`]: the agent's verbs as data for the kit's registry, the photo filter, and the
//!   edit each verb makes on one sidecar, guarded per unit.
//!
//! Reading and writing are one build; the one feature, `mutants`, plants bugs for the tests.
#![forbid(unsafe_code)]

pub mod develop;
pub mod file;
pub mod index;
pub mod jpeg;
pub mod merge;
pub mod model;
pub mod mutant;
pub mod pack;
pub mod verbs;
pub mod xmp;
