# Changelog

## v0.1.0: the first tag, pairs with kit v0.29.1

**Requires `k2-mpc-base` v0.29.1**, checked out beside this repo: the kit keeps which images a
file held and who wrote each, and elects the base of a save over its own write, and a node's
attributes go to it as `index::Attrs`; both are new in v0.29.1. The crate version is `0.1.0`;
`Cargo.lock` and `fuzz/Cargo.lock` record k2-mpc-base 0.29.1. The tag carries the fuzz crate, as
the tags of the other packs without a cut do.

What the first tag holds: the XMP of sidecars and of JPEGs, read into units keyed by namespace
and property path and written back by patching the original text (DNG, TIFF and other raw files
are read and paired with their sidecars, never written into); the photo's structure index; the
merge of an app's save per unit, from the base the kit elects, where a clash keeps both files;
and agent verbs for ratings, labels, titles, captions, keywords and the named develop controls,
range-checked. The parts below are the history of the work before this tag.

- **The kit elects the base; the pack holds no facts** (breaking, for a host and for a caller of
  `merge`). A kit after v0.28.3 keeps which images a file held, and who wrote each, with the doc's
  versions, and asks the pack's `merge3_bytes` from the last outside save and from each image it
  wrote since, taking the merge only when every one agrees (k2-mpc-base, `docs/SESSIONS.md`, "A
  save over the kit's write"). So the pack merges per unit from the base it is handed, from its
  three inputs alone, and a restart changes nothing.
  - Gone: `XmpPack::outside_saved`, `XmpPack::kit_wrote`, `XmpPack::merge`, `MergeSetup`, and in
    `merge` `SaveFacts`, `decide`, `Decision`, `Base`, `Unknown`, `Rule`, `Keep`, `ASSUMED` and
    `KIT_WRITES_MAX`. A host hands the pack nothing; `XmpPack` is its limits alone.
  - With no facts handed over (a new pack, or after a restart), every save the kit asked about
    kept both. Now a save that read the agent's write in merges, also after a restart; a stale
    one keeps both, as it did.
  - The rows: `tests/kit_disk.rs` runs every case under the kit with no host facts (a racing save,
    a save that read the agent's write, a stale save after a write-back, a stale save under a
    lease, a restart, a clash). The G3 rows that needed the kit's choice of base moved there from
    `tests/g3.rs`; the facts rows in `tests/merge.rs` (the veto, the restart, the count) went with
    the facts, and the merge rows show what the pack answers from each candidate. Two new planted
    bugs, `MergeFromOurs` and `ClashMerged`, each caught by its kit row (`tests/mutants.rs`).

- **A test that isn't run says so** (tests and tooling; no library change): `scripts/not-run.sh`, in
  `scripts/check.sh`, names each test a plain run leaves out (`#[ignore]`d, behind a feature, switched
  off in the manifest) as `NOT RUN:` with its reason and counts them, and fails on a test that returns
  early when what it needs isn't there.
  The public corpus test
  did that and counted as passed: it is `#[ignore]`d now, fails without its folder, and
  `scripts/public-corpus.sh` fetches the files and runs it.
- **The writer's tests are shown to fail** (tests and tooling; no change to what the pack does):
  `tests/mutants.rs`, with the test-only feature `mutants`, plants four bugs in the patch writer, one
  at a time, and each must be caught by its named row: a property dropped on a write (once with the
  writer's read-back check in place, once without it), a new property under a prefix the file binds
  to another namespace, and a change in length the packet's padding doesn't take. `scripts/check.sh`
  runs it. No host enables the feature; without it the planted code is a constant `false`.
- **Requires a kit whose draft nodes hold their attributes as `index::Attrs`** (k2-mpc-base
  v0.29.1): the index hands them over in that type, so a large file's index takes less memory. The
  nodes, their attributes and the stored index are the same, and the index format is unchanged.
- `scripts/check-yanked.sh` and its self-test `scripts/test-check-yanked.sh`, in `scripts/check.sh`
  (tooling; no library change): no tracked `Cargo.lock` may pin a version its registry has yanked
  (cargo-deny's advisories check, its yanked rule alone deciding; it fails closed without
  cargo-deny or the registry's index). The self-test moves one lock to a yanked version with
  cargo and must see exactly that finding. The kit's `tools/check-yanked.sh` and
  `tools/test-check-yanked.sh`, word for word.
- `scripts/check-advisories.sh` and its self-test `scripts/test-check-advisories.sh`, in
  `scripts/check.sh` (tooling; no library change): check.sh fails on any RustSec advisory in a
  tracked lock (a vulnerability; an unmaintained, unsound or notice advisory; a yanked version)
  that `scripts/advisories-ignore.txt` doesn't name, and on an entry there that matches nothing.
  The list names RUSTSEC-2026-0215 (`smallstr`, unmaintained, reached through the kit). The
  self-test moves one lock to `serde_json` 1.0.154 with cargo and must see exactly its three
  advisories. The kit's `tools/check-advisories.sh` and `tools/test-check-advisories.sh`, word
  for word.

**Writing is on.** The XMP patent-licence question was answered yes: the pack reads and writes
XMP in a default build. The `write` feature is gone (there are no features), so the writer, the
merge of an app's save and the verbs' edits are always built; `XmpPack` merges an app's save and
lets agents write. DNG and other raw files are never written into.

**A clash is a whole-file conflict.** Where the person and an agent changed one unit
differently, `XmpPack` answers the kit with `BlobMerge::Conflict` (the kit keeps both: the file
holds the person's save, the agent's version is a version and the conflict copy). Before, the
agent's value was held in pack memory only, and a restart lost it. `MergeSetup::conflicts` is
gone; `merge::Conflicts` stays, not wired into the pack, for the kit's durable held conflicts.
`merge_app_save` still reports each clash.

**The stale guard (G3).** With no app view of the photo, the base fell back to the kit's (what
the file held before the save). After a kit write that is our own write, so an app's stale save
read as the person reverting it, and the merge dropped the agent's change with no conflict.
`BaseSelect::base_for` now returns `Option`; `None` (the base isn't known exactly) keeps both.
`AppViews` returns `None` for a photo it has no view of.

**The base rule: facts elect, content only vetoes.** The base was the app's previous save the
pack had seen, looked up by the photo's identity in the save's content (`xmpMM:DocumentID`,
else `crs:RawFileName`). That save could be older than the one the app saved on (the kit takes
most outside saves in without the pack), and against it an agent's change could read as no
change and be lost. Now (`merge::decide`, `merge::SaveFacts`), under the named assumption "one
outside writer at a time" (`merge::ASSUMED`):
- (α) the kit wrote nothing since the last outside save: the base is that save;
- (β) it did: the candidates are the last outside save, then each kit write up to what the file
  held, and the pack merges only if every candidate gives the same merge;
- otherwise (no facts, more than `KIT_WRITES_MAX` kit writes, an unreadable image, or what the
  file held is not the newest image the facts name) the kit keeps both.
The host hands the facts over (`XmpPack::outside_saved`, `XmpPack::kit_wrote`) until the kit's
S0 keeps them; without them every merge the kit asks for keeps both. `BaseSelect`, `KitBase`
and `AppViews` are gone; `MergeSetup` holds `facts`. The kit's row for a stale save after our
write is on the file (`tests/kit_disk.rs`) runs in every check: the kit asks the pack (or keeps
both) whenever it wrote since the last outside save, as it has since kit v0.14.0; on kit
v0.13.1 it took that save in without asking, and the row fails there.

**The base after a restart.** The app views were in memory, so after a restart the base fell
back to what the file held, which could be our own write, and a stale save dropped the agent's
change (closed by the stale guard above). The facts are in memory too: after a restart the
base is unknown, and every save keeps both until the host hands over the next outside save; a
kit write alone doesn't make it known (`SaveFacts::forget` is a restart). Stated in the README
and on `MergeSetup`, with rows.

**Keywords, added on one side and removed on the other: what the merge does.** The research
said an added keyword survives the person removing it; the README said the person's value always
wins. Neither is what the code does. Each keyword is its own unit, so an add and a removal of one
keyword never come from one base and never clash: the base decides which side changed it, and
when the base isn't sure (a save without a keyword the kit wrote) the kit keeps both. The README
says so, with a row.

The pack's first slices: reads and writes XMP sidecars, and the XMP embedded in JPEGs.

- `jpeg`: our own JPEG segment walker: up to the first scan, every length checked, malformed
  input refused with a typed `JpegError`. The standard XMP APP1 segment is read; Extended XMP is
  put back together for the GUID `xmpNote:HasExtendedXMP` names (any order, no gap, no overlap,
  the full length capped). A write replaces only the standard XMP segment (or puts one in after
  APP0 and Exif) and keeps every other byte; a packet over 65,502 bytes is refused, and Extended
  XMP is never written. `read_head` reads a JPEG only up to its first scan, for the index.
- `file`: `XmpFile`, a photo's XMP as a sidecar or a JPEG holds it: one model (a unit has the
  same key and version in either), written back through the patch writer and checked (the units
  as asked, a JPEG's other bytes byte-identical). DNG, TIFF and raw files are never written into
  (`FileError::Dng`: "writes into DNG files are not allowed; use the sidecar"). `write_atomic`:
  a temporary file beside the target, synced, then renamed.
- The index (`index_file`, was `index_sidecar`), the merge and the verbs read and write JPEGs as
  they do sidecars; `verbs::edit_file` edits a sidecar or JPEG on disk, atomically.
  `MergeError` and `VerbRefused` carry a `FileError` where they carried the reader's or writer's
  error; `VerbRefused::Io` is new.
- A fuzz target for the JPEG walker and the XMP it holds (`fuzz/fuzz_targets/jpeg.rs`).
- Merge rows on JPEG: the person's app saves the JPEG while an agent changed another property,
  and both land in the app's JPEG (every byte outside its XMP segment as the app saved it); the
  same property, and the file keeps the person's value while the agent's is held as a conflict
  (the same conflict, with the same id, as in sidecars). An agent's change to a property the
  app's JPEG holds in Extended XMP is held as a conflict. Never last-writer-wins.

- `xmp`: our own XMP reader on roxmltree: the RDF/XML forms XMP uses (attribute and element
  properties, `rdf:Bag`, `rdf:Seq`, `rdf:Alt`, language alternatives, structs, `rdf:resource`,
  several descriptions, the `x:xmpmeta` and `<?xpacket?>` wrappers and padding), namespaces by
  URI, bounded by limits; every other form refused with fixed text. The writer patches the
  original text: only named properties change, and the result is read back and checked.
- `model`: units keyed by (namespace URI, property path); keywords as sets; one unit per
  language; develop fields as units or coupled groups; understood, derived and carried classes;
  per-unit versions; the photo's fingerprint and durable key; the kit Map it maps onto.
- `develop`: the controls an agent may set, range-checked, on known process versions only; the
  coupled groups.
- `index` and `pack`: `XmpPack`, the kit's `BlobPack` for a sidecar, indexing a photo with its
  keywords, develop units and carried namespaces (by URI only); a folder of sidecars as photos;
  pairing images and sidecars under stem and full naming.
- `merge`: an app's save merged per unit against the app's own previous save (a stub of the
  kit's S0 behind `BaseSelect`); the person's value wins in the file and the agent's is held as
  a conflict to take.
- `verbs`: the agent's verbs as file verbs for the kit's registry, the photo filter, and each
  verb's edit on one sidecar, guarded per unit.
- Rows on generated sidecars in every spelling; the public corpus (CC0 raws from raw.pixls.us,
  by reference); `fuzz/` targets for the reader, the index and the writer.
