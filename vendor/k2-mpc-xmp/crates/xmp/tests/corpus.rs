//! The public corpus: CC0 raw files from raw.pixls.us, fetched by reference
//! and run by name by `scripts/public-corpus.sh`: a plain run leaves the test out, and it fails without
//! its folder (`XMP_PUBLIC_CORPUS`), where every listed file must be there at its checksum.
//!
//! The site has no sidecars, so each raw is paired with a sidecar of our own (stem naming, its
//! raw file name inside), the folder is paired and indexed, and an agent's edit is written and
//! read back. Any XMP packet a raw carries (found by scanning for the packet's markers, as XMP
//! Part 3 describes; never written) is read: it must read, or be refused with a reason. Only
//! counts are printed, never a packet's values.

mod support;

use std::path::PathBuf;

use k2_mpc_base::index::IndexLimits;
use k2_mpc_xmp::index::{index_file, index_folder, pair, Naming};
use k2_mpc_xmp::model::{hex, photo_key, Model};
use k2_mpc_xmp::verbs::{edit, Op};
use k2_mpc_xmp::xmp::{Change, Limits, NewValue, Packet, NS_XMP};
use support::{rich, sidecar, Opts, P};

const MANIFEST: &str = include_str!("corpus/manifest.tsv");

fn entries() -> Vec<(String, String, String)> {
    MANIFEST
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            assert_eq!(f.len(), 4, "manifest row: name, url, licence, sha256");
            (f[0].to_owned(), f[2].to_owned(), f[3].to_owned())
        })
        .collect()
}

fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    hay.get(from..)?
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|i| i + from)
}

/// XMP packets inside a file: each `x:xmpmeta` (or `x:xapmeta`) element, with its packet
/// wrapper when it has one.
fn packets(bytes: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let start = [&b"<x:xmpmeta"[..], b"<x:xapmeta"]
            .iter()
            .filter_map(|n| find(bytes, n, at))
            .min();
        let Some(s) = start else { break };
        let close: &[u8] = if bytes[s..].starts_with(b"<x:xapmeta") {
            b"</x:xapmeta>"
        } else {
            b"</x:xmpmeta>"
        };
        let Some(e) = find(bytes, close, s) else {
            break;
        };
        let mut lo = s;
        let mut hi = e + close.len();
        let back = s.saturating_sub(256).max(at);
        if let Some(b) = find(&bytes[..s], b"<?xpacket begin", back) {
            if let Some(pe) = find(bytes, b"<?xpacket end", hi) {
                if let Some(q) = find(bytes, b"?>", pe) {
                    if pe - hi < 64 * 1024 {
                        lo = b;
                        hi = q + 2;
                    }
                }
            }
        }
        out.push(&bytes[lo..hi]);
        at = hi;
    }
    out
}

#[test]
#[ignore = "the public corpus: scripts/public-corpus.sh runs it"]
fn public_corpus() {
    let dir = std::env::var_os("XMP_PUBLIC_CORPUS")
        .map(PathBuf::from)
        .expect("XMP_PUBLIC_CORPUS: the public files' folder (scripts/fetch-corpus.sh)");
    let l = Limits::default();
    let il = IndexLimits::new(100_000, 64, 64 << 20, 64 << 10);
    let rows = entries();
    assert!(rows.len() >= 10, "the manifest lists the set");
    let (mut found, mut read, mut refused) = (0, 0, 0);
    let mut names: Vec<String> = Vec::new();
    let mut sidecars: Vec<(String, Vec<u8>)> = Vec::new();
    for (name, lic, sha) in &rows {
        assert_eq!(lic, "CC0-1.0", "{name}: CC0 entries only");
        let bytes = std::fs::read(dir.join(name))
            .unwrap_or_else(|e| panic!("{name}: not in the corpus folder ({e})"));
        // the durable photo key is the raw's content digest: the manifest's sha256
        let key = photo_key(&mut bytes.as_slice()).unwrap();
        assert_eq!(&hex(key.as_bytes()), sha, "{name}: checksum");
        for pk in packets(&bytes) {
            found += 1;
            match Packet::parse(pk, &l) {
                Ok(p) => {
                    read += 1;
                    assert_eq!(p.to_bytes(), pk, "{name}: a packet round-trips");
                    let _ = Model::of(&p);
                    let _ = index_file(pk, &l, &il);
                    if p.descriptions.is_empty() {
                        continue;
                    }
                    // the writer on a real packet: a rating, read back, the rest exact
                    let out = p
                        .patch(
                            &[Change::Set {
                                ns: NS_XMP.into(),
                                name: "Rating".into(),
                                value: NewValue::Text("2".into()),
                            }],
                            &l,
                        )
                        .unwrap_or_else(|e| panic!("{name}: a packet's patch: {e}"));
                    let back = Model::of(&Packet::parse(&out, &l).unwrap());
                    assert_eq!(back.rating(), Some(2), "{name}");
                }
                Err(e) => {
                    refused += 1;
                    println!("public corpus: {name}: a packet refused: {e}");
                }
            }
        }
        // a sidecar of our own beside it, stem-named, naming its raw
        let mut props = rich();
        for p in props.iter_mut() {
            if let P::S("crs", "RawFileName", v) = p {
                v.clone_from(name);
            }
        }
        let stem = name.rsplit_once('.').unwrap().0;
        let sc = sidecar(
            &Opts {
                meta: true,
                xpacket: true,
                ..Opts::default()
            },
            &props,
        );
        let edited = edit(&sc, &[Op::Rating(5)], &[], &l).expect("an agent's edit");
        assert_eq!(
            Model::of(&Packet::parse(&edited, &l).unwrap()).rating(),
            Some(5)
        );
        names.push(name.clone());
        names.push(format!("{stem}.xmp"));
        sidecars.push((format!("{stem}.xmp"), sc));
    }
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let paired = pair(&refs);
    assert!(paired.orphans.is_empty(), "{:?}", paired.orphans);
    assert_eq!(paired.photos.len(), rows.len());
    for ph in &paired.photos {
        assert!(
            matches!(&ph.sidecar, Some((_, Naming::Stem))),
            "{}: paired by stem",
            ph.image
        );
    }
    let draft = index_folder(&sidecars, &l, &il).unwrap();
    assert_eq!(draft.nodes.len(), rows.len() + 1);
    for (n, (name, _, _)) in draft.nodes[1..].iter().zip({
        let mut r = rows.clone();
        r.sort_by(|a, b| {
            let s = |x: &str| format!("{}.xmp", x.rsplit_once('.').unwrap().0);
            s(&a.0).cmp(&s(&b.0))
        });
        r
    }) {
        assert_eq!(
            n.attrs.get("raw_file"),
            Some(name.as_str()),
            "the sidecar names its raw"
        );
    }
    println!(
        "public corpus: {} raw files at their checksums; {found} embedded packets, {read} read, {refused} refused",
        rows.len()
    );
}
