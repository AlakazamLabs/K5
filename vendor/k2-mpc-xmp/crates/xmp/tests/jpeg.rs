//! JPEG: the segment walker and its refusals, the standard and Extended XMP, the writer that
//! replaces only the XMP segment (every other byte compared), a JPEG with no XMP, a packet too
//! big for one segment, DNG and TIFF never written, the atomic write on disk, and the same
//! units, versions and index nodes as a sidecar. Every JPEG is generated here.

mod support;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use k2_mpc_base::index::{IndexLimits, IndexRefused};
use k2_mpc_base::session::BlobPack;
use k2_mpc_xmp::file::{sniff, write_atomic, write_target, FileError, Holder, Sniffed, XmpFile};
use k2_mpc_xmp::index::index_file;
use k2_mpc_xmp::jpeg::{read_head, Jpeg, JpegError, STANDARD_MAX, XMP_HEADER};
use k2_mpc_xmp::merge::{merge_app_save, MergeError};
use k2_mpc_xmp::model::{Key, Model};
use k2_mpc_xmp::pack::XmpPack;
use k2_mpc_xmp::verbs::{edit, edit_file, Op, VerbRefused};
use k2_mpc_xmp::xmp::{Limits, Packet, NS_DC, NS_XMP, NS_XMP_NOTE};
use support::{
    exif, ext_seg, jfif, jpeg, plain, rich, scan, seg, sidecar, tables, uri, xmp_seg, Opts, P, SOI,
};

fn l() -> Limits {
    Limits::default()
}

fn read(b: &[u8]) -> XmpFile<'_> {
    XmpFile::read(b, &l()).expect("reads")
}

fn model(b: &[u8]) -> Model {
    read(b).model()
}

/// Every byte but the standard XMP segment's, part by part, found by our own test-side walk
/// of the segments: the start of image, each other segment, and the scan to the end.
fn non_xmp(b: &[u8]) -> Vec<Vec<u8>> {
    let j = Jpeg::parse(b).expect("walks");
    let mut out = vec![b[..2].to_vec()];
    for s in &j.segments {
        let standard = s.marker == 0xe1 && b[s.data.clone()].starts_with(XMP_HEADER);
        if !standard {
            out.push(b[s.range.clone()].to_vec());
        }
    }
    out.push(b[j.scan..].to_vec());
    out
}

fn markers(b: &[u8]) -> Vec<u8> {
    Jpeg::parse(b)
        .expect("walks")
        .segments
        .iter()
        .map(|s| s.marker)
        .collect()
}

fn tmp(tag: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let d = std::env::temp_dir().join(format!(
        "k2xmp-jpeg-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn names(d: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(d)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[test]
fn the_walker_reads_segments_and_stops_at_the_scan() {
    let pk = plain(&rich());
    let b = jpeg(&[jfif(), exif(), xmp_seg(&pk)]);
    let j = Jpeg::parse(&b).unwrap();
    assert_eq!(markers(&b), vec![0xe0, 0xe1, 0xe1, 0xdb, 0xc0, 0xc4, 0xfe]);
    // the segments tile the bytes from the start of image to the scan
    let mut at = 2;
    for s in &j.segments {
        assert_eq!(s.range.start, at);
        assert_eq!(s.marker_at, at, "no fill bytes here");
        assert_eq!(s.data.start, s.marker_at + 4);
        at = s.range.end;
    }
    assert_eq!(at, j.scan);
    assert_eq!(&b[j.scan..], &scan()[..], "the scan and after: never read");
    assert_eq!(j.standard(), Ok(Some(2)));
    assert_eq!(j.standard_packet(), Ok(Some(&pk[..])));
    assert_eq!(j.kept().concat().len(), b.len() - xmp_seg(&pk).len());

    // fill bytes before a marker belong to its segment
    let mut f = SOI.to_vec();
    f.extend_from_slice(&[0xff, 0xff]);
    f.extend(jfif());
    f.extend(tables());
    f.extend(scan());
    let jf = Jpeg::parse(&f).unwrap();
    assert_eq!(jf.segments[0].range.start, 2);
    assert_eq!(jf.segments[0].marker_at, 4);
    assert_eq!(jf.segments[0].marker, 0xe0);

    // reading only the head: up to the scan's marker, the same segments
    let head = read_head(&mut &b[..], 1 << 20)
        .unwrap()
        .expect("under the cap");
    assert_eq!(head, &b[..j.scan + 2]);
    assert_eq!(Jpeg::parse(&head).unwrap().segments, j.segments);
    assert_eq!(read(&head).model(), read(&b).model());
    assert_eq!(read_head(&mut &b[..], 64).unwrap(), None, "over the cap");
    let fh = read_head(&mut &f[..], 1 << 20).unwrap().unwrap();
    assert_eq!(Jpeg::parse(&fh).unwrap().segments, jf.segments);
}

#[test]
fn malformed_input_is_refused_with_a_typed_error() {
    use JpegError::*;
    let cases: Vec<(Vec<u8>, JpegError)> = vec![
        (vec![], NotJpeg),
        (vec![0xff], NotJpeg),
        (b"GIF89a".to_vec(), NotJpeg),
        (vec![0xff, 0xd8], NoScan),
        (vec![0xff, 0xd8, 0x00, 0xff, 0xda], NoMarker { at: 2 }),
        (vec![0xff, 0xd8, 0xff, 0xe0, 0x00], Truncated { at: 2 }),
        (
            vec![0xff, 0xd8, 0xff, 0xe0, 0x00, 0x01],
            BadLength { at: 2 },
        ),
        (
            vec![0xff, 0xd8, 0xff, 0xe0, 0x00, 0x00],
            BadLength { at: 2 },
        ),
        (
            vec![0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, 1, 2, 3],
            Truncated { at: 2 },
        ),
        (vec![0xff, 0xd8, 0xff, 0xd9, 0xff, 0xda], NoScan),
        (vec![0xff, 0xd8, 0xff, 0x00], BadMarker { at: 2, marker: 0 }),
        (
            vec![0xff, 0xd8, 0xff, 0xd8],
            BadMarker {
                at: 2,
                marker: 0xd8,
            },
        ),
        (
            vec![0xff, 0xd8, 0xff, 0xd3],
            BadMarker {
                at: 2,
                marker: 0xd3,
            },
        ),
        (
            vec![0xff, 0xd8, 0xff, 0x01],
            BadMarker {
                at: 2,
                marker: 0x01,
            },
        ),
        (vec![0xff, 0xd8, 0xff, 0xff, 0xff], NoScan),
    ];
    for (b, want) in cases {
        assert_eq!(Jpeg::parse(&b).map(|_| ()), Err(want.clone()), "{b:02x?}");
        if b.starts_with(&[0xff, 0xd8]) {
            assert_eq!(
                XmpFile::read(&b, &l()).map(|_| ()),
                Err(FileError::Jpeg(want)),
                "{b:02x?}"
            );
        }
    }
    // a JPEG cut anywhere before its scan is refused, never a panic
    let good = jpeg(&[jfif(), exif(), xmp_seg(&plain(&rich()))]);
    let scan_at = Jpeg::parse(&good).unwrap().scan;
    for n in 0..scan_at + 2 {
        assert!(Jpeg::parse(&good[..n]).is_err(), "cut at {n}");
        assert!(XmpFile::read(&good[..n], &l()).is_err(), "cut at {n}");
    }
    assert!(Jpeg::parse(&good[..scan_at + 2]).is_ok());
    // two standard XMP segments: refused, to read and to write
    let pk = plain(&rich());
    let two = jpeg(&[xmp_seg(&pk), xmp_seg(&pk)]);
    assert_eq!(
        XmpFile::read(&two, &l()).map(|_| ()),
        Err(FileError::Jpeg(TwoStandard))
    );
    assert_eq!(
        Jpeg::parse(&two).unwrap().with_packet(&pk),
        Err(TwoStandard)
    );
    // a packet that isn't XMP: the reader's refusal
    let bad = jpeg(&[xmp_seg(b"<not xmp")]);
    assert!(matches!(XmpFile::read(&bad, &l()), Err(FileError::Read(_))));
    // the text never carries the file's content
    let text: &[u8] = b"<x:xmpmeta xmlns:x='adobe:ns:meta/'><secret-word></x:xmpmeta>";
    let secret = jpeg(&[xmp_seg(text)]);
    let e = XmpFile::read(&secret, &l()).unwrap_err().to_string();
    assert!(!e.contains("secret"), "{e}");
}

/// The same packet in a sidecar and in a JPEG: the same units, the same versions, the same
/// index nodes.
#[test]
fn a_jpeg_reads_to_the_same_units_and_versions_as_its_sidecar() {
    let il = IndexLimits::new(1000, 64, 1 << 20, 4096);
    for o in Opts::all().into_iter().step_by(17) {
        let pk = sidecar(&o, &rich());
        let b = jpeg(&[jfif(), exif(), xmp_seg(&pk)]);
        let (fs, fj) = (read(&pk), read(&b));
        assert_eq!(fs.holder(), Holder::Sidecar);
        assert_eq!(fj.holder(), Holder::Jpeg);
        let (ms, mj) = (fs.model(), fj.model());
        assert_eq!(ms, Model::of(&Packet::parse(&pk, &l()).unwrap()));
        assert_eq!(mj, ms, "{o:?}");
        for k in ms.units.keys() {
            assert_eq!(mj.version(k), ms.version(k), "{o:?} {k}");
        }
        assert_eq!(
            index_file(&b, &l(), &il).unwrap(),
            index_file(&pk, &l(), &il).unwrap(),
            "{o:?}"
        );
    }
}

#[test]
fn a_write_replaces_only_the_xmp_segment() {
    let ops = [
        Op::Rating(5),
        Op::KeywordAdd {
            keyword: "new".into(),
            parent: None,
        },
        Op::Caption {
            lang: "x-default".into(),
            text: "Harbour & sea".into(),
        },
    ];
    for o in [
        Opts::default(),
        Opts {
            xpacket: true,
            meta: true,
            ..Opts::default()
        },
        Opts {
            elem: true,
            split: true,
            crlf: true,
            bom: true,
            ..Opts::default()
        },
    ] {
        let pk = sidecar(&o, &rich());
        let b = jpeg(&[jfif(), exif(), xmp_seg(&pk)]);
        let out = edit(&b, &ops, &[], &l()).expect("edits");
        // every byte outside the XMP segment, the entropy-coded data among them, as it was
        assert_eq!(non_xmp(&out), non_xmp(&b), "{o:?}");
        assert!(out.ends_with(&scan()), "{o:?}");
        assert_eq!(markers(&out), markers(&b), "{o:?}: the segments, in order");
        let m = model(&out);
        assert_eq!(m.rating(), Some(5));
        assert!(m.keywords().contains(&"new"));
        assert_eq!(
            m.lang(NS_DC, "description", "x-default"),
            Some("Harbour & sea")
        );
        // the packet written is the one the same edit writes into the sidecar
        let side = edit(&pk, &ops, &[], &l()).unwrap();
        let j = Jpeg::parse(&out).unwrap();
        assert_eq!(j.standard_packet(), Ok(Some(&side[..])), "{o:?}");
        // the segment's length is its new size
        let s = &j.segments[2];
        let len = u16::from_be_bytes([out[s.marker_at + 2], out[s.marker_at + 3]]);
        assert_eq!(usize::from(len), 2 + XMP_HEADER.len() + side.len());
    }

    // fill bytes before the XMP segment's marker stay
    let pk = plain(&rich());
    let mut filled = vec![0xff, 0xff];
    filled.extend(xmp_seg(&pk));
    let b = jpeg(&[jfif(), filled]);
    let out = edit(&b, &[Op::Rating(1)], &[], &l()).unwrap();
    let j = Jpeg::parse(&out).unwrap();
    assert_eq!(j.segments[1].marker_at - j.segments[1].range.start, 2);
    assert_eq!(j.kept(), Jpeg::parse(&b).unwrap().kept());
    assert_eq!(non_xmp(&out), non_xmp(&b));
    assert_eq!(model(&out).rating(), Some(1));

    // nothing to change: the same bytes
    let same = edit(&b, &[Op::Rating(3)], &[], &l()).unwrap();
    assert_eq!(same, b);
}

#[test]
fn a_jpeg_without_xmp_gets_a_segment_after_app0_and_exif() {
    let b = jpeg(&[jfif(), exif()]);
    let f = read(&b);
    assert!(f.packet().is_none());
    assert_eq!(f.model(), Model::default());
    let il = IndexLimits::new(1000, 64, 1 << 20, 4096);
    let d = index_file(&b, &l(), &il).unwrap();
    assert_eq!(d.nodes.len(), 1);
    assert_eq!(d.nodes[0].kind, "photo");

    let out = edit(&b, &[Op::Rating(4)], &[], &l()).unwrap();
    assert_eq!(
        markers(&out),
        vec![0xe0, 0xe1, 0xe1, 0xdb, 0xc0, 0xc4, 0xfe]
    );
    let j = Jpeg::parse(&out).unwrap();
    assert_eq!(j.standard(), Ok(Some(2)), "after APP0 and the Exif segment");
    assert_eq!(non_xmp(&out), non_xmp(&b));
    assert_eq!(model(&out).rating(), Some(4));
    // the new packet is a whole packet a sidecar reader takes
    let p = Packet::parse(j.standard_packet().unwrap().unwrap(), &l()).unwrap();
    assert!(p.wrapper.xpacket && p.wrapper.meta);

    // no APP0: first after the start of image; an APP2 after APP0 comes after the XMP
    let bare = jpeg(&[]);
    let out = edit(&bare, &[Op::Rating(2)], &[], &l()).unwrap();
    assert_eq!(Jpeg::parse(&out).unwrap().standard(), Ok(Some(0)));
    assert_eq!(non_xmp(&out), non_xmp(&bare));
    let icc = jpeg(&[jfif(), seg(0xe2, b"ICC_PROFILE\0\x01\x01")]);
    let out = edit(&icc, &[Op::Rating(2)], &[], &l()).unwrap();
    assert_eq!(markers(&out)[..3], [0xe0, 0xe1, 0xe2]);
    assert_eq!(non_xmp(&out), non_xmp(&icc));
}

#[test]
fn a_packet_too_big_for_one_segment_is_refused() {
    let pk = plain(&[P::S("xmp", "Rating", "1".into())]);
    let b = jpeg(&[jfif(), xmp_seg(&pk)]);
    let long = "a".repeat(70_000);
    let op = Op::Caption {
        lang: "x-default".into(),
        text: long.clone(),
    };
    match edit(&b, std::slice::from_ref(&op), &[], &l()) {
        Err(VerbRefused::Write(FileError::Jpeg(JpegError::PacketTooBig { bytes, limit }))) => {
            assert!(bytes > STANDARD_MAX);
            assert_eq!(limit, STANDARD_MAX);
        }
        r => panic!("{:?}", r.map(|v| v.len())),
    }
    // a sidecar has no such limit
    let side = edit(&pk, &[op], &[], &l()).unwrap();
    assert_eq!(
        model(&side).lang(NS_DC, "description", "x-default"),
        Some(long.as_str())
    );
    // the boundary, on the segment writer itself
    let j = Jpeg::parse(&b).unwrap();
    let max = " ".repeat(STANDARD_MAX).into_bytes();
    let at_max = j.with_packet(&max).unwrap();
    let k = Jpeg::parse(&at_max).unwrap();
    assert_eq!(k.segments[1].data.len(), XMP_HEADER.len() + STANDARD_MAX);
    let over = " ".repeat(STANDARD_MAX + 1).into_bytes();
    assert_eq!(
        j.with_packet(&over),
        Err(JpegError::PacketTooBig {
            bytes: STANDARD_MAX + 1,
            limit: STANDARD_MAX
        })
    );
}

const GUID: &str = "0123456789ABCDEF0123456789ABCDEF";
const RDF: &str = "xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"";

fn standard_with(guid: &str, extra: &str) -> Vec<u8> {
    format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF {RDF}><rdf:Description rdf:about=\"\" \
         xmlns:xmp=\"{NS_XMP}\" xmlns:xmpNote=\"{NS_XMP_NOTE}\" xmp:Rating=\"3\" \
         xmpNote:HasExtendedXMP=\"{guid}\"{extra}/></rdf:RDF></x:xmpmeta>"
    )
    .into_bytes()
}

fn extended_packet(extra: &str) -> Vec<u8> {
    format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF {RDF}><rdf:Description rdf:about=\"\" \
         xmlns:dc=\"{NS_DC}\" xmlns:ex=\"{}\"{extra}><dc:subject><rdf:Bag><rdf:li>far</rdf:li>\
         <rdf:li>near</rdf:li></rdf:Bag></dc:subject><ex:Big>{}</ex:Big></rdf:Description>\
         </rdf:RDF></x:xmpmeta>",
        uri("ex"),
        "long text ".repeat(300)
    )
    .into_bytes()
}

/// The Extended XMP `ext` as segments under `guid`: three chunks, out of order.
fn ext_segs(guid: &str, ext: &[u8]) -> Vec<Vec<u8>> {
    let full = ext.len() as u32;
    let (a, b) = (ext.len() / 3, 2 * ext.len() / 3);
    vec![
        ext_seg(guid, full, b as u32, &ext[b..]),
        ext_seg(guid, full, 0, &ext[..a]),
        ext_seg(guid, full, a as u32, &ext[a..b]),
    ]
}

fn with_extended(std_pk: &[u8], segs: Vec<Vec<u8>>) -> Vec<u8> {
    let mut head = vec![jfif(), xmp_seg(std_pk)];
    head.extend(segs);
    jpeg(&head)
}

#[test]
fn extended_xmp_is_put_back_together() {
    let ext = extended_packet("");
    let mut segs = ext_segs(GUID, &ext);
    // a segment under another GUID: not this packet's, skipped
    segs.push(ext_seg(&"F".repeat(32), 5, 0, b"other"));
    let b = with_extended(&standard_with(GUID, ""), segs);
    let f = read(&b);
    assert!(f.extended().is_some());
    let m = f.model();
    assert_eq!(m.rating(), Some(3));
    assert_eq!(m.keywords(), vec!["far", "near"]);
    assert!(m.text(uri("ex"), "Big").is_some());
    assert!(
        m.get(&Key::prop(NS_XMP_NOTE, "HasExtendedXMP")).is_none(),
        "the GUID is the file's plumbing, not a unit"
    );
    assert_eq!(
        Jpeg::parse(&b).unwrap().extended(GUID, 1 << 20),
        Ok(ext.clone())
    );
    assert!(f
        .props()
        .all(|p| !(p.ns == NS_XMP_NOTE && p.name == "HasExtendedXMP")));
}

#[test]
fn malformed_extended_xmp_is_refused() {
    let ext = extended_packet("");
    let full = ext.len() as u32;
    let std_pk = standard_with(GUID, "");
    let refused = |segs: Vec<Vec<u8>>| match XmpFile::read(&with_extended(&std_pk, segs), &l()) {
        Err(FileError::Jpeg(e)) => e,
        r => panic!("{:?}", r.map(|f| f.model())),
    };
    let (a, b) = (ext.len() / 3, 2 * ext.len() / 3);
    let chunk = |off: usize, end: usize| ext_seg(GUID, full, off as u32, &ext[off..end]);
    assert_eq!(
        refused(vec![chunk(0, a), chunk(b, ext.len())]),
        JpegError::Extended("a gap between chunks")
    );
    assert_eq!(
        refused(vec![chunk(0, a), chunk(a - 1, b), chunk(b, ext.len())]),
        JpegError::Extended("two chunks overlap")
    );
    assert_eq!(
        refused(vec![chunk(0, a), chunk(0, a), chunk(a, ext.len())]),
        JpegError::Extended("two chunks overlap")
    );
    assert_eq!(
        refused(vec![chunk(0, a), chunk(a, b)]),
        JpegError::Extended("the chunks end before the full length")
    );
    assert_eq!(
        refused(vec![
            chunk(0, a),
            ext_seg(GUID, full + 1, a as u32, &ext[a..])
        ]),
        JpegError::Extended("the chunks name different full lengths")
    );
    assert_eq!(
        refused(vec![ext_seg(GUID, 4, 0, b"too long")]),
        JpegError::Extended("a chunk runs past the full length")
    );
    assert_eq!(
        refused(vec![ext_seg(GUID, 4, 0, b"")]),
        JpegError::Extended("an empty chunk")
    );
    assert_eq!(
        refused(vec![]),
        JpegError::Extended("no segment holds the GUID the standard packet names")
    );
    assert_eq!(
        refused(vec![seg(0xe1, k2_mpc_xmp::jpeg::EXTENDED_HEADER)]),
        JpegError::Extended("a segment shorter than its header")
    );
    let mut bad_guid = ext_seg(GUID, full, 0, &ext);
    bad_guid[4 + 35] = b'G';
    assert_eq!(
        refused(vec![bad_guid]),
        JpegError::Extended("a segment's GUID is not 32 hex digits")
    );
    // the full length is capped before anything is put together
    assert_eq!(
        refused(vec![ext_seg(GUID, u32::MAX, 0, b"x")]),
        JpegError::ExtendedTooBig {
            bytes: u64::from(u32::MAX),
            limit: l().max_bytes
        }
    );
    // a HasExtendedXMP that isn't a GUID
    match XmpFile::read(
        &with_extended(&standard_with("not-a-guid", ""), ext_segs(GUID, &ext)),
        &l(),
    ) {
        Err(FileError::Jpeg(JpegError::Extended(_))) => {}
        r => panic!("{:?}", r.map(|f| f.model())),
    }
    // a property in both the standard and the Extended XMP
    let both = extended_packet(&format!(" xmlns:xmp=\"{NS_XMP}\" xmp:Rating=\"1\""));
    match XmpFile::read(&with_extended(&std_pk, ext_segs(GUID, &both)), &l()) {
        Err(FileError::Both) => {}
        r => panic!("{:?}", r.map(|f| f.model())),
    }
}

#[test]
fn extended_xmp_is_kept_and_never_written() {
    let ext = extended_packet("");
    let b = with_extended(&standard_with(GUID, ""), ext_segs(GUID, &ext));
    // a property in the standard packet: written; the Extended XMP segments kept
    let out = edit(&b, &[Op::Rating(1)], &[], &l()).unwrap();
    assert_eq!(non_xmp(&out), non_xmp(&b));
    let m = model(&out);
    assert_eq!(m.rating(), Some(1));
    assert_eq!(m.keywords(), vec!["far", "near"]);
    // the GUID is still named, so the Extended XMP is still read
    assert!(read(&out).extended().is_some());
    // a property held in the Extended XMP: refused, never moved or dropped
    let kw = Op::KeywordAdd {
        keyword: "mid".into(),
        parent: None,
    };
    assert_eq!(
        edit(&b, &[kw], &[], &l()),
        Err(VerbRefused::Write(FileError::InExtended))
    );
}

#[test]
fn dng_and_tiff_are_never_written() {
    const DNG_SAYS: &str = "writes into DNG files are not allowed; use the sidecar";
    let mut tiff_le = b"II*\0\x08\0\0\0".to_vec();
    tiff_le.extend_from_slice(&[0u8; 32]);
    let mut tiff_be = b"MM\0*\0\0\0\x08".to_vec();
    tiff_be.extend_from_slice(&[0u8; 32]);
    let big = b"II+\0\x08\0\0\0\x10\0\0\0\0\0\0\0".to_vec();
    for t in [&tiff_le, &tiff_be, &big] {
        assert_eq!(sniff(t), Sniffed::Tiff);
        assert_eq!(
            XmpFile::read(t, &l()).map(|_| ()),
            Err(FileError::Tiff),
            "read from its sidecar"
        );
        let e = edit(t, &[Op::Rating(1)], &[], &l()).unwrap_err();
        assert_eq!(e, VerbRefused::Write(FileError::Dng));
        assert!(e.to_string().ends_with(DNG_SAYS), "{e}");
        let side = plain(&rich());
        assert_eq!(
            merge_app_save(&side, &side, t, &l()).map(|m| m.bytes),
            Err(MergeError::Write(FileError::Dng))
        );
    }
    assert_eq!(FileError::Dng.to_string(), DNG_SAYS);

    // by name: DNG, TIFF and raw files are refused; only sidecars and JPEGs are written
    for (n, want) in [
        ("IMG_1.dng", Err(FileError::Dng)),
        ("IMG_1.DNG", Err(FileError::Dng)),
        ("scan.tif", Err(FileError::Dng)),
        ("scan.TIFF", Err(FileError::Dng)),
        ("IMG_1.CR3", Err(FileError::Dng)),
        ("IMG_1.nef", Err(FileError::Dng)),
        ("IMG_1.png", Err(FileError::NotWritable)),
        ("IMG_1", Err(FileError::NotWritable)),
        ("IMG_1.xmp", Ok(Holder::Sidecar)),
        ("IMG_1.JPG", Ok(Holder::Jpeg)),
        ("IMG_1.jpeg", Ok(Holder::Jpeg)),
    ] {
        assert_eq!(write_target(Path::new(n)), want, "{n}");
    }

    // on disk: refused before anything is written, the file as it was
    let d = tmp("dng");
    let dng = d.join("IMG_1.dng");
    std::fs::write(&dng, &tiff_le).unwrap();
    assert_eq!(
        edit_file(&dng, &[Op::Rating(1)], &[], &l()),
        Err(VerbRefused::Write(FileError::Dng))
    );
    // a JPEG's name on a TIFF's bytes: still refused, by the content
    let fake = d.join("fake.jpg");
    std::fs::write(&fake, &tiff_le).unwrap();
    assert_eq!(
        edit_file(&fake, &[Op::Rating(1)], &[], &l()),
        Err(VerbRefused::Write(FileError::Dng))
    );
    // a sidecar's name on a JPEG's bytes: not what its name says
    let odd = d.join("odd.xmp");
    let j = jpeg(&[jfif(), xmp_seg(&plain(&rich()))]);
    std::fs::write(&odd, &j).unwrap();
    assert_eq!(
        edit_file(&odd, &[Op::Rating(1)], &[], &l()),
        Err(VerbRefused::Write(FileError::NotWritable))
    );
    assert_eq!(std::fs::read(&dng).unwrap(), tiff_le);
    assert_eq!(std::fs::read(&fake).unwrap(), tiff_le);
    assert_eq!(std::fs::read(&odd).unwrap(), j);
    assert_eq!(names(&d), vec!["IMG_1.dng", "fake.jpg", "odd.xmp"]);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn edits_on_disk_are_atomic() {
    let d = tmp("atomic");
    let p = d.join("IMG_2.jpg");
    let b = jpeg(&[jfif(), exif(), xmp_seg(&plain(&rich()))]);
    std::fs::write(&p, &b).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o640)).unwrap();
    }
    assert_eq!(edit_file(&p, &[Op::Rating(5)], &[], &l()), Ok(true));
    let now = std::fs::read(&p).unwrap();
    assert_eq!(model(&now).rating(), Some(5));
    assert_eq!(non_xmp(&now), non_xmp(&b));
    assert_eq!(names(&d), vec!["IMG_2.jpg"], "no temporary file left");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o640, "the file keeps its permissions");
    }
    // nothing to change: not written
    assert_eq!(edit_file(&p, &[Op::Rating(5)], &[], &l()), Ok(false));
    // a refused edit: the file as it was
    assert_eq!(
        edit_file(&p, &[Op::Rating(9)], &[], &l()),
        Err(VerbRefused::Range("rating"))
    );
    assert_eq!(std::fs::read(&p).unwrap(), now);
    // a sidecar on disk
    let s = d.join("IMG_2.xmp");
    std::fs::write(&s, plain(&rich())).unwrap();
    assert_eq!(edit_file(&s, &[Op::Rating(2)], &[], &l()), Ok(true));
    assert_eq!(model(&std::fs::read(&s).unwrap()).rating(), Some(2));
    // a missing file
    assert!(matches!(
        edit_file(&d.join("gone.jpg"), &[Op::Rating(1)], &[], &l()),
        Err(VerbRefused::Io(_))
    ));
    assert_eq!(names(&d), vec!["IMG_2.jpg", "IMG_2.xmp"]);

    // the rename fails (a folder is in the way): the temporary file goes, nothing else moves
    let sub = d.join("sub");
    std::fs::create_dir(&sub).unwrap();
    assert!(write_atomic(&sub, b"bytes").is_err());
    assert!(sub.is_dir());
    assert_eq!(names(&d), vec!["IMG_2.jpg", "IMG_2.xmp", "sub"]);
    // no such folder: nothing is made
    assert!(write_atomic(&d.join("none").join("x.jpg"), b"bytes").is_err());
    assert_eq!(names(&d), vec!["IMG_2.jpg", "IMG_2.xmp", "sub"]);
    let _ = std::fs::remove_dir_all(&d);
}

/// The pack indexes a JPEG from its head only: an image far over the reader's limit still
/// indexes, while a sidecar over it is refused.
#[test]
fn the_pack_indexes_a_jpeg_from_its_head() {
    let il = IndexLimits::new(1000, 64, 1 << 20, 4096);
    let pk = plain(&rich());
    let mut b = jpeg(&[jfif(), exif(), xmp_seg(&pk)]);
    b.resize(b.len() + (256 << 10), 0x5a);
    let pack = XmpPack {
        limits: Limits {
            max_bytes: 16 << 10,
            ..Limits::default()
        },
    };
    assert!(b.len() > pack.limits.max_bytes);
    let d = pack.index(&mut &b[..], b.len() as u64, &il).unwrap();
    assert_eq!(d, index_file(&pk, &Limits::default(), &il).unwrap());
    let mut big_side = pk.clone();
    big_side.resize(big_side.len() + (32 << 10), b' ');
    assert!(matches!(
        pack.index(&mut &big_side[..], big_side.len() as u64, &il),
        Err(IndexRefused::Unreadable { .. })
    ));
    // a malformed JPEG: refused with fixed text
    assert!(matches!(
        pack.index(&mut &b"\xff\xd8\x00"[..], 3, &il),
        Err(IndexRefused::Unreadable { .. })
    ));
}
