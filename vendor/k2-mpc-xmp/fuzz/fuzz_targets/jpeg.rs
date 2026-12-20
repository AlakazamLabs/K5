//! The JPEG segment walker and the XMP extractor on any bytes: a walk or a typed refusal,
//! never a panic. A walk's segments tile the bytes up to the scan, and reading only the head
//! finds the same segments. A file that reads is written (a rating set): the write succeeds or
//! refuses for a stated reason, reads back as asked, and keeps every byte outside the XMP
//! segment; its own check failing is a finding.
#![no_main]

use k2_mpc_xmp::file::{FileError, Holder, XmpFile};
use k2_mpc_xmp::jpeg::{read_head, Jpeg, JpegError};
use k2_mpc_xmp::model::{Key, Unit};
use k2_mpc_xmp::xmp::{Limits, WriteError, NS_XMP};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let limits = Limits::new(1 << 20, 50_000, 64, 5_000, 5_000, 1 << 16);
    if let Ok(j) = Jpeg::parse(data) {
        let mut at = 2;
        for s in &j.segments {
            assert_eq!(s.range.start, at, "the segments tile the head");
            assert!(s.marker_at >= s.range.start);
            assert_eq!(s.data.start, s.marker_at + 4);
            assert_eq!(s.data.end, s.range.end);
            at = s.range.end;
        }
        assert_eq!(j.scan, at);
        let head = read_head(&mut &data[..], 1 << 20)
            .expect("reading memory")
            .expect("under the cap");
        let h = Jpeg::parse(&head).expect("the head walks");
        assert_eq!(h.segments, j.segments, "the head, the same segments");
        assert_eq!(h.scan, j.scan);
    }
    let Ok(f) = XmpFile::read(data, &limits) else {
        return;
    };
    let now = f.model();
    let mut want = now.clone();
    want.units
        .insert(Key::prop(NS_XMP, "Rating"), Unit::Text("4".into()));
    match f.write_model(&now, &want, &limits) {
        Ok(out) => {
            let back = XmpFile::read(&out, &limits).expect("a written file reads");
            assert_eq!(back.model(), want);
            assert_eq!(back.holder(), f.holder());
            if f.holder() == Holder::Jpeg {
                let (a, b) = (Jpeg::parse(data).unwrap(), Jpeg::parse(&out).unwrap());
                assert_eq!(a.kept(), b.kept(), "only the XMP segment changed");
            }
        }
        Err(
            FileError::InExtended
            | FileError::Jpeg(JpegError::PacketTooBig { .. })
            | FileError::Write(WriteError::NoDescription | WriteError::BadName),
        ) => {}
        Err(e) => panic!("the write failed: {e}"),
    }
});
