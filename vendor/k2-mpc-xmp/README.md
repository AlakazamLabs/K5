# k2-mpc-xmp

The photo-metadata pack for the multiplayer kit (`k2-mpc-base`): reads and writes XMP sidecars
and the XMP embedded in JPEGs, so a person in their photo app and agents can rate, keyword,
caption and adjust the same photos at once, merged per property.

The pack reads and writes XMP in one build: no feature changes what it does. Writing relies on the
patent licence that comes with the XMP specification (`NOTICE.md`). DNG, TIFF and other raw files are
read and paired with their sidecars, and never written into: "writes into DNG files are not
allowed; use the sidecar".

## What it does

Each photo's XMP is the shared document: its sidecar, or for a JPEG the XMP in the JPEG itself.
It is read into units keyed by (namespace URI, property path), so two people's changes to
different properties never collide, and a unit is the same unit, with the same version, whichever
file holds it:

- **ratings, labels, titles, captions**: one unit each; a caption's languages are separate units;
- **keywords**: a set, one unit per keyword (`dc:subject`), kept in step with the hierarchical
  paths (`lr:hierarchicalSubject`);
- **develop settings** (`crs:`): the controls an agent may set (exposure, contrast, highlights,
  shadows, whites, blacks, texture, clarity, dehaze, vibrance, saturation, temperature, tint, the
  crop), named and range-checked, on known process versions only; coupled fields (white balance,
  crop, tone curve, profile, process version) merge as one unit;
- **everything else** (unknown namespaces, history, masks, regions, every other develop field,
  the packet wrapper, comments and whitespace): carried byte-exact, never edited. A paired `.acr`
  file is never read or written.

The pack never claims to reproduce a raw developer's look: it carries numbers.

When the person's app saves, its save is merged per unit against **the image the app made it
on** (the app rewrites the whole sidecar from its catalog, so its stale fields are not edits;
diffed against our own write, they would read as the person reverting the agent).

**The base rule, and its one assumption: the kit's.** Facts elect the base; a file's content never
does. The facts are which images the file held and who wrote each, and the kit keeps them with the
doc's versions (k2-mpc-base, `docs/SESSIONS.md`, "A save over the kit's write"), so a restart
changes nothing and the host hands the pack none. The rule rests on one named assumption, **"one
outside writer at a time"**: a photo app leaves no owner file beside a sidecar, so a save was made
on the last outside save or on an image after it. Two apps saving one sidecar from stale catalogs
in turn break it; the fact that will replace it is an in-file base stamp.

- The kit wrote nothing to the file since the last outside save: it hands the pack that save (what
  the file held) as the base.
- The kit wrote since: it hands the pack the last outside save, then each image it wrote, up to
  what the file held, one merge each, and takes the merge only if every one gives the same bytes;
  otherwise it keeps both. A save that read our writes in merges; a stale save disagrees on
  exactly the units we wrote, and keeps both.
- Otherwise the kit keeps both without asking: no outside save among the doc's latest versions it
  reads, or more than 8 images of its own since the last outside save.

The pack merges from the base it is handed, from its three inputs alone, and holds nothing between
saves. Nothing in a file's content (a document ID, a value only one image has) chooses the base.

Where the person and an agent changed the same unit differently (a clash), the whole save is a conflict:
the kit keeps both, so the file holds the person's save and the agent's version is kept whole (a
version, and the conflict copy). Never last-writer-wins. The pack holds no agent value in its
memory, where a restart would lose it; holding one clash per unit waits for the kit's durable held
conflicts (`merge::Conflicts` is that code, not wired into the pack). The same holds for a JPEG
the app saves: the merged file is the app's JPEG, with only its XMP segment rewritten.

**A keyword one side adds and the other removes.** Each keyword is its own unit (there or not),
merged three-way, so an add and a removal of one keyword never come from the same base (an add
needs it absent, a removal present): they never clash, and neither side wins by rule ("an added
keyword survives" and "the person's value wins" are both wrong here). The base decides. A keyword
an agent added that the person's app never saw is kept; a keyword the person removed that the
agent left alone is removed. When the person's save lacks a keyword the kit wrote to the file, the
kit can't tell a removal from a save made before our write: the candidates disagree, and it
keeps both (the file holds the person's save, without it; the agent's version, with it, is the
conflict copy).

**JPEG.** Our own segment walker reads a JPEG's marker segments up to its first scan, checking
every length and refusing malformed input with a typed error. The standard XMP segment (APP1,
`http://ns.adobe.com/xap/1.0/`) is read, and Extended XMP (APP1,
`http://ns.adobe.com/xmp/extension/`) is put back together for the GUID the standard packet
names, with no gap, no overlap and the length capped. A write replaces only the standard XMP
segment, or puts one in after the APP0 and Exif segments; every other byte, the image data among
them, stays exactly as it was. A packet too big for one segment (65,502 bytes) is refused: Extended
XMP is not written, and a property held in it is never changed. On disk, a file is written
atomically: a temporary file beside it, then a rename.

## Crates and folders

- **`crates/xmp`** (`k2-mpc-xmp`): the pack.
  - `xmp`: our own XMP reader on `roxmltree`, and the patch writer: only the named properties
    are rewritten, and the result is read back and checked.
  - `jpeg`: our own JPEG segment walker, the standard and Extended XMP, and the segment writer.
  - `file`: a photo's XMP as a sidecar or a JPEG holds it, read into one model and written back;
    the DNG and TIFF refusal; the atomic write on disk.
  - `model`: the units, their classes and versions, the photo's fingerprint and durable key, and
    the kit Map the model maps onto. `develop`: the develop table.
  - `index`, `pack`: `XmpPack`, the kit's `BlobPack` for a sidecar or a JPEG (a photo node with
    its keywords, develop units and carried namespaces, by URI only; a JPEG is read only up to its
    first scan); a folder of sidecars as photos; pairing images with sidecars under stem
    (`IMG_0001.xmp`) and full (`IMG_0001.CR3.xmp`) naming.
  - `merge`: the merge of an app's save per unit, from the base the kit elects (the pack holds
    no facts; the kit keeps them with the doc's versions).
  - `verbs`: the agent's verbs as data for the kit's registry (`photo list`, `photo show`,
    `rating set`, `flag set`, `label set`, `keyword add`, `keyword remove`, `title set`,
    `caption set`, `develop set` absolute and relative, `crop set`, `conflicts list`,
    `conflict take`), the photo filter, and each verb's edit on one sidecar or JPEG (in memory,
    or on disk with `edit_file`), guarded per unit with `--if-version`. The host wires the
    command line.
- **`fuzz/`**: cargo-fuzz targets for the reader, the index, the writer and the JPEG segment
  walker (`publish = false`, never shipped).
- **`scripts/`**: `check.sh` (the repo's checks), `check-licences.sh` (every dependency's licence,
  transitively, at the locked versions), `oss-check.sh`, `check-private.sh` (its patterns come
  from outside the tree), `fetch-corpus.sh`.

## The kit

The pack takes the kit (`k2-mpc-base`) by path, from a checkout beside this repo's, with the lock
committed. It needs a kit that elects the base of a save over its own write (the kit's
v0.29.1). A host vendors the kit at that tag beside
this repo. A build job ships the kit with the repo: `--with k2-mpc-base@<rev>`.

Build and test: `scripts/check.sh`, on a build machine.

## Test data

The fixtures are sidecars the tests generate, in every RDF spelling, and JPEGs the tests generate
segment by segment (they never decode as images: only markers and lengths are read, and every
byte outside the XMP is compared). The public corpus is CC0 raw
files from raw.pixls.us, listed by source, licence and sha256 in
`crates/xmp/tests/corpus/manifest.tsv` and never committed:
`scripts/public-corpus.sh [DIR]` fetches them and runs the test that reads them by name (a plain run
leaves it out, and `scripts/not-run.sh` says so).

## Licence

Licensed under either of the Apache License, Version 2.0 (`LICENSE-APACHE`) or the MIT licence
(`LICENSE-MIT`), at your option. Unless you explicitly state otherwise, any contribution
intentionally submitted for inclusion in this work, as defined in the Apache-2.0 licence, is
dual-licensed as above, without any additional terms or conditions. Third-party notices are in
`NOTICE.md`.
