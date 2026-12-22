//! A run's output on disk: records of a stream byte, a big-endian u32
//! length and the bytes. Offsets in the API count output bytes only, so any
//! offset up to the end is a valid place to go on from.
//!
//! What is stored, record headers included, stays within the run's cap;
//! output past it is dropped and counted, and a last `sys` record says so.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use k5_guest_proto::{STDERR, STDOUT};

const HEADER: usize = 5;
/// The service's own lines.
const SYS: u8 = 3;

/// What a [`Writer`] writes to: a file, or a test's disk that fills up.
pub trait LogFile: Write + Seek {
    fn cut(&mut self, len: u64) -> std::io::Result<()>;
}

impl LogFile for File {
    fn cut(&mut self, len: u64) -> std::io::Result<()> {
        self.set_len(len)
    }
}

pub struct Writer<F: LogFile = File> {
    f: F,
    cap: u64,
    stored: u64,
    dropped: u64,
    /// Output bytes kept so far (the next offset).
    pub offset: u64,
    /// Half a record is at the end and couldn't be taken away: nothing may
    /// follow it.
    torn: bool,
    /// Stopped by [`Writer::stop`], not at the cap.
    stopped: bool,
}

impl Writer {
    pub fn create(p: &Path, cap: u64) -> std::io::Result<Self> {
        let f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(p)?;
        Ok(Writer { f, cap, stored: 0, dropped: 0, offset: 0, torn: false, stopped: false })
    }
}

impl<F: LogFile> Writer<F> {
    fn put(&mut self, stream: u8, b: &[u8]) {
        if self.torn {
            self.dropped += b.len() as u64;
            return;
        }
        let mut rec = Vec::with_capacity(HEADER + b.len());
        rec.push(stream);
        rec.extend_from_slice(&(b.len() as u32).to_be_bytes());
        rec.extend_from_slice(b);
        // A full disk loses output, never the run.
        match self.f.write_all(&rec) {
            Ok(()) => {
                self.stored += rec.len() as u64;
                self.offset += b.len() as u64;
            }
            Err(_) => {
                self.dropped += b.len() as u64;
                self.cap = 0;
                // Part of the record may be written: back to the last whole
                // one, or a later record would be read out of step.
                self.torn = self.f.cut(self.stored).is_err() || self.f.seek(SeekFrom::Start(self.stored)).is_err();
            }
        }
    }

    pub fn out(&mut self, stream: u8, b: &[u8]) {
        let room = self.cap.saturating_sub(self.stored).saturating_sub(HEADER as u64);
        let keep = b.len().min(usize::try_from(room).unwrap_or(usize::MAX));
        self.dropped += (b.len() - keep) as u64;
        if keep < b.len() {
            // Cut once: nothing later slips into the room left.
            self.cap = 0;
        }
        if keep > 0 {
            self.put(stream, &b[..keep]);
        }
    }

    /// Bytes in the file.
    pub fn stored(&self) -> u64 {
        self.stored
    }

    /// Bytes in the file once `n` more of output are, as far as the cap
    /// lets them.
    pub fn stored_with(&self, n: usize) -> u64 {
        (self.stored + (HEADER + n) as u64).min(self.cap).max(self.stored)
    }

    /// No more output is kept; `line` says why, now.
    pub fn stop(&mut self, line: &str) {
        self.cap = 0;
        self.stopped = true;
        self.put(SYS, line.as_bytes());
    }

    pub fn finish(&mut self) {
        if self.dropped > 0 {
            let line = if self.stopped { format!("{} bytes of output weren't kept\n", self.dropped) } else { format!("the output was cut at the log limit: {} bytes dropped\n", self.dropped) };
            self.put(SYS, line.as_bytes());
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Record {
    /// The offset after it.
    pub next: u64,
    pub stream: &'static str,
    pub data: Vec<u8>,
}

/// Reads a log that may still be growing.
pub struct Reader {
    f: BufReader<File>,
    /// File position of the next record header.
    at: u64,
    offset: u64,
    /// Bytes of the first record before the asked offset.
    skip: u64,
    /// Where `f` stands, and the file's length when last asked: kept here, so
    /// a record costs no system call of its own.
    pos: u64,
    len: u64,
    /// How often the length was asked for.
    #[cfg(test)]
    asked: u64,
}

impl Reader {
    /// `None`: `from` is past the log's end.
    pub fn open(p: &Path, from: u64) -> std::io::Result<Option<Self>> {
        let mut r = Reader { f: BufReader::new(File::open(p)?), at: 0, offset: 0, skip: 0, pos: 0, len: 0, #[cfg(test)] asked: 0 };
        while r.offset < from {
            let Some((_, len)) = r.header()? else { return Ok(None) };
            if r.offset + len > from {
                r.skip = from - r.offset;
                break;
            }
            r.offset += len;
            r.at += HEADER as u64 + len;
        }
        Ok(Some(r))
    }

    /// Is the file at least `end` long? Asks the file only when the last
    /// answer was too short.
    fn has(&mut self, end: u64) -> std::io::Result<bool> {
        if end > self.len {
            #[cfg(test)]
            {
                self.asked += 1;
            }
            self.len = self.f.get_ref().metadata()?.len();
        }
        Ok(end <= self.len)
    }

    /// The next header, if its whole record is there. Leaves the file
    /// right after the header.
    fn header(&mut self) -> std::io::Result<Option<(u8, u64)>> {
        let body = self.at + HEADER as u64;
        if !self.has(body)? {
            return Ok(None);
        }
        if self.pos != self.at {
            self.f.seek_relative(self.at as i64 - self.pos as i64)?;
            self.pos = self.at;
        }
        let mut h = [0u8; HEADER];
        match self.f.read_exact(&mut h) {
            Ok(()) => self.pos = body,
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                // The writer took half a record back since: ask again.
                self.f.seek(SeekFrom::Start(self.at))?;
                (self.pos, self.len) = (self.at, 0);
                return Ok(None);
            }
            Err(e) => return Err(e),
        }
        let len = u32::from_be_bytes([h[1], h[2], h[3], h[4]]) as u64;
        if !self.has(body + len)? {
            // Not all there yet. The header may be half of a record the
            // writer takes back: read it, and the file's length, again next
            // time (a shorter record may stand there then).
            self.f.seek(SeekFrom::Start(self.at))?;
            (self.pos, self.len) = (self.at, 0);
            return Ok(None);
        }
        Ok(Some((h[0], len)))
    }

    /// Whole records, about `max` bytes of them. Empty: nothing new yet.
    pub fn read(&mut self, max: usize) -> std::io::Result<Vec<Record>> {
        let mut out = Vec::new();
        let mut n = 0;
        while n < max {
            let Some((stream, len)) = self.header()? else { break };
            let mut data = vec![0u8; len as usize];
            self.f.read_exact(&mut data)?;
            self.at += HEADER as u64 + len;
            self.pos = self.at;
            self.offset += len;
            data.drain(..std::mem::take(&mut self.skip) as usize);
            n += data.len() + HEADER;
            out.push(Record { next: self.offset, stream: if stream == STDOUT { "out" } else if stream == STDERR { "err" } else { "sys" }, data });
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(p: &Path, from: u64) -> Vec<(u64, &'static str, Vec<u8>)> {
        let mut r = Reader::open(p, from).unwrap().unwrap();
        let mut v = Vec::new();
        loop {
            let b = r.read(8).unwrap();
            if b.is_empty() {
                return v;
            }
            v.extend(b.into_iter().map(|x| (x.next, x.stream, x.data)));
        }
    }

    #[test]
    fn any_offset_goes_on_where_it_says() {
        let p = k2_node::util::temp_dir("runlog").join("l");
        let mut w = Writer::create(&p, 1 << 20).unwrap();
        w.out(STDOUT, b"hello ");
        w.out(STDERR, b"warn");
        w.out(STDOUT, b"world");
        w.finish();
        assert_eq!(all(&p, 0), [(6, "out", b"hello ".to_vec()), (10, "err", b"warn".to_vec()), (15, "out", b"world".to_vec())]);
        let whole = b"hello warnworld";
        for from in 0..=15u64 {
            let got: Vec<u8> = all(&p, from).into_iter().flat_map(|x| x.2).collect();
            assert_eq!(got, whole[from as usize..], "from {from}");
        }
        assert!(Reader::open(&p, 16).unwrap().is_none(), "past the end");
        assert!(Writer::create(&p, 1).is_err(), "never over an old log");
    }

    /// A disk with room for `room` bytes: a write past it stores what fits,
    /// then fails, as ENOSPC does.
    struct Full {
        f: File,
        room: u64,
        cut_fails: bool,
    }

    impl Write for Full {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            let left = self.room.saturating_sub(self.f.stream_position()?) as usize;
            if left == 0 && !b.is_empty() {
                return Err(std::io::Error::from_raw_os_error(libc::ENOSPC));
            }
            self.f.write(&b[..b.len().min(left)])
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Seek for Full {
        fn seek(&mut self, p: SeekFrom) -> std::io::Result<u64> {
            self.f.seek(p)
        }
    }

    impl LogFile for Full {
        fn cut(&mut self, len: u64) -> std::io::Result<()> {
            if self.cut_fails {
                return Err(std::io::Error::other("planted"));
            }
            self.f.set_len(len)
        }
    }

    /// A record the disk took half of is taken back, so the service's last
    /// line after it is read as itself.
    #[test]
    fn a_record_cut_by_a_full_disk_leaves_the_log_readable() {
        for cut_fails in [false, true] {
            let p = k2_node::util::temp_dir("runlog-full").join("l");
            let f = File::create(&p).unwrap();
            let mut w = Writer { f: Full { f, room: 40, cut_fails }, cap: 1 << 20, stored: 0, dropped: 0, offset: 0, torn: false, stopped: false };
            w.out(STDOUT, b"whole");
            // Short of its end by less than the last line is long, which would
            // fill it up.
            w.out(STDOUT, &[b'x'; 60]);
            // Room again before the end.
            w.f.room = 1 << 20;
            w.finish();
            let got = all(&p, 0);
            assert_eq!(got[0], (5, "out", b"whole".to_vec()));
            if cut_fails {
                assert_eq!(got.len(), 1, "nothing follows half a record: {got:?}");
            } else {
                assert_eq!((got.len(), got[1].1), (2, "sys"), "{got:?}");
                assert!(String::from_utf8_lossy(&got[1].2).contains("60 bytes dropped"));
            }
        }
    }

    /// Many small records cost no system call each.
    #[test]
    fn small_records_don_t_each_ask_for_the_file_s_length() {
        let p = k2_node::util::temp_dir("runlog-small").join("l");
        let mut w = Writer::create(&p, 1 << 20).unwrap();
        for _ in 0..10_000 {
            w.out(STDOUT, b"x");
        }
        let mut r = Reader::open(&p, 5_000).unwrap().unwrap();
        let mut n = 0;
        loop {
            let k = r.read(4096).unwrap().len();
            if k == 0 {
                break;
            }
            n += k;
        }
        assert_eq!(n, 5_000);
        assert!(r.asked <= 3, "asked {} times", r.asked);
    }

    #[test]
    fn a_growing_log_gives_only_whole_records() {
        let p = k2_node::util::temp_dir("runlog-grow").join("l");
        let mut w = Writer::create(&p, 1 << 20).unwrap();
        let mut r = Reader::open(&p, 0).unwrap().unwrap();
        assert!(r.read(99).unwrap().is_empty());
        w.out(STDOUT, b"one");
        assert_eq!(r.read(99).unwrap().len(), 1);
        // Half a record.
        w.f.write_all(&[STDOUT, 0, 0, 0, 9, b'x']).unwrap();
        assert!(r.read(99).unwrap().is_empty());
        w.f.write_all(b"12345678").unwrap();
        assert_eq!(r.read(99).unwrap()[0].data, b"x12345678");
    }

    /// A record the writer took back and wrote again shorter, while a
    /// reader waited for the first one: the reader reads the new one once
    /// it is whole, and never past the file's end.
    #[test]
    fn a_reader_waiting_on_a_record_taken_back_reads_the_shorter_one() {
        let p = k2_node::util::temp_dir("runlog-back").join("l");
        let mut w = Writer::create(&p, 1 << 20).unwrap();
        let mut r = Reader::open(&p, 0).unwrap().unwrap();
        w.out(STDOUT, b"one");
        assert_eq!(r.read(99).unwrap().len(), 1);
        let at = w.f.stream_position().unwrap();
        // Half of a 60-byte record: the reader waits for it.
        w.f.write_all(&[STDOUT, 0, 0, 0, 60]).unwrap();
        w.f.write_all(&[b'x'; 30]).unwrap();
        assert!(r.read(99).unwrap().is_empty());
        // Taken back; a 20-byte record in its place, half of it there.
        w.f.set_len(at).unwrap();
        w.f.seek(SeekFrom::Start(at)).unwrap();
        w.f.write_all(&[SYS, 0, 0, 0, 20]).unwrap();
        w.f.write_all(&[b'y'; 10]).unwrap();
        assert!(r.read(99).unwrap().is_empty(), "half a record");
        w.f.write_all(&[b'y'; 10]).unwrap();
        let got = r.read(99).unwrap();
        assert_eq!((got.len(), got[0].stream, &got[0].data[..]), (1, "sys", &[b'y'; 20][..]));
    }

    #[test]
    fn the_stored_log_stays_within_its_cap_and_says_what_was_dropped() {
        let p = k2_node::util::temp_dir("runlog-cap").join("l");
        let mut w = Writer::create(&p, 1000).unwrap();
        for i in 0..900u32 {
            w.out(if i % 2 == 0 { STDOUT } else { STDERR }, b"x");
        }
        assert!(w.stored <= 1000 && std::fs::metadata(&p).unwrap().len() <= 1000, "headers count");
        let kept = w.offset;
        w.finish();
        let last = all(&p, 0).pop().unwrap();
        assert_eq!(last.1, "sys");
        let text = String::from_utf8(last.2).unwrap();
        assert!(text.contains(&format!("{} bytes dropped", 900 - kept)));
        // The client shows a sys line behind its own `[k5c] `: none here, or
        // it reads `[k5c] [k5c] the output was cut…`.
        assert!(!text.starts_with('['), "{text:?}");
    }
}
