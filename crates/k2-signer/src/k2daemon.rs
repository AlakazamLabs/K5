//! K2's own Linux daemon byte checks, for project `k2`'s compute-built
//! daemons (a port of `scripts/lib/check-daemon-asset.py`, which k2sign
//! runs on the same asset):
//! - an ELF64 little-endian file for the arch;
//! - exactly one `K2_DAEMON_BUILD v=<version> os=linux arch=<arch>;` marker;
//! - no test-keys or test-pins flag from any K2 crate, and no test-build
//!   flag (k2-core's `test-util`);
//! - every embedded helper named and hashed ([`helper_problems`]): exactly
//!   one `K5_HELPER_REC v=1 name=<name> sha256=<hex>;` record per helper of
//!   [`HELPERS_LINUX`], each naming an embedded ELF for the arch with that
//!   sha256 whose bytes hold exactly one `K5HELPER:v1:<name>` NUL-ended mark
//!   of the same name; no extra record, no carried-hash program without a
//!   record, no mark outside the recorded helpers. A daemon older than
//!   [`FIRST_RECORDED_VERSION`] with no records is checked on its hash:
//!   k2-ptyd embedded, an ELF for the arch whose sha256 hex the daemon
//!   carries. A helper added after the records began has its own line
//!   ([`REQUIRED_FROM`]): the pane is required from [`PANE_REQUIRED_FROM`],
//!   allowed but not required below it.
//!
//! And the k5 command's program beside it (`k5-cli-linux-<arch>`, signed
//! with the daemon's key; k2sign runs the same checks): an ELF64
//! little-endian file for the arch with at least one `K5_CLI_VERSION=<v>`
//! NUL-ended mark, every one of them the release's version.

use crate::{refused, R};

// K2_HELPERS_BEGIN: the helpers a Linux daemon names in its K5_HELPER_REC
// records. Written inline in each of the five checkers (this file,
// check-daemon-asset.py, compute_release.py, linux-ptyd-embed.sh,
// k2sign.py: they are pinned one by one on the signing machine and run
// isolated, so there is no shared file); tests/release/embedded-helpers.sh
// fails when they differ. Records are Linux-only: the standalone macOS
// daemon names ptyd, export and the pane in its __K2EMBED payload (k2sign.py
// checks it), and the macOS app's daemon embeds nothing.
pub const HELPERS_LINUX: &[&str] = &["ptyd", "export", "deskd", "pane"];
// K2_HELPERS_END

/// The first daemon version whose build writes the helper records. A daemon
/// below it with no records is an already-trusted release and is checked on
/// its embedded hash alone; at or above it, no records (or an incomplete
/// set) is refused. It is set in the landing commit, the same in
/// k2daemon.rs, check-daemon-asset.py and k2sign.py (the identity test
/// checks); until then it is the placeholder, which reads as "every daemon
/// must name its helpers", and a release build of k2-signer fails (below).
pub const FIRST_RECORDED_VERSION: &str = "0.47.7";
const PLACEHOLDER: &str = "SET-AT-LANDING";

/// A first recorded version with nothing below it, for checking a daemon
/// as one at or above the line whatever its version (`--require-records`;
/// "0.0.0" would let a 0.0.0-rc.N pass on its hash): the placeholder.
pub const NOTHING_OLDER: &str = PLACEHOLDER;

/// The first daemon version that must embed the agent pane (its name mark
/// is `pane`). A daemon below it may embed one (checked like any helper)
/// but need not; at or above it, no pane is "missing". It is set in
/// S2b-2's landing commit, the same in k2daemon.rs, check-daemon-asset.py
/// and k2sign.py (the identity test checks); the placeholder reads as
/// "every daemon must embed the pane", and a release build of k2-signer
/// fails (below). It keeps the releases between S2b-1's landing and S2b-2's
/// (and any fix release cut from that range) signable.
pub const PANE_REQUIRED_FROM: &str = "0.47.7";

/// Each helper's version line, for the helpers that have their own: a
/// helper listed here is required at or above its version and allowed
/// below it. ptyd, export and deskd are not listed: they are required from
/// [`FIRST_RECORDED_VERSION`], on every daemon that carries records at all.
pub const REQUIRED_FROM: &[(&str, &str)] = &[("pane", PANE_REQUIRED_FROM)];

const fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

// A release build (scripts/k2sign/build-k2-signer.sh, what the signing
// machine installs) never ships the placeholder.
#[cfg(not(debug_assertions))]
const _: () = assert!(
    !same(FIRST_RECORDED_VERSION, PLACEHOLDER),
    "FIRST_RECORDED_VERSION is still the placeholder: it is set in the landing commit"
);
#[cfg(not(debug_assertions))]
const _: () = assert!(
    !same(PANE_REQUIRED_FROM, PLACEHOLDER),
    "PANE_REQUIRED_FROM is still the placeholder: it is set in S2b-2's landing commit"
);

/// Whether `FIRST_RECORDED_VERSION` is still the placeholder.
pub const fn first_recorded_is_placeholder() -> bool {
    same(FIRST_RECORDED_VERSION, PLACEHOLDER)
}

/// Whether `PANE_REQUIRED_FROM` is still the placeholder.
pub const fn pane_required_from_is_placeholder() -> bool {
    same(PANE_REQUIRED_FROM, PLACEHOLDER)
}

const TEST_FLAGS: &[&[u8]] = &[
    b"K2_ROOT_HELPER_TEST_KEYS_ENABLED",
    b"K2_NODE_TEST_KEYS_ENABLED",
    b"K2_APP_ENGINE_TEST_KEYS_ENABLED",
    b"K2_SEW_TEST_PINS_ENABLED",
    // k2-core's test-util (a daemon built by `cargo test`).
    b"K2_DAEMON_TEST_BUILD_ENABLED",
];

/// The arch of a K2 Linux daemon asset name, if it is one.
pub fn daemon_arch(asset: &str) -> Option<&'static str> {
    match asset {
        "k2-daemon-linux-x86_64" => Some("x86_64"),
        "k2-daemon-linux-aarch64" => Some("aarch64"),
        _ => None,
    }
}

/// The arch of a K2 Linux k5-cli asset name, if it is one.
pub fn k5_arch(asset: &str) -> Option<&'static str> {
    match asset {
        "k5-cli-linux-x86_64" => Some("x86_64"),
        "k5-cli-linux-aarch64" => Some("aarch64"),
        _ => None,
    }
}

fn machine_of(arch: &str) -> Option<u16> {
    match arch {
        "x86_64" => Some(62),
        "aarch64" => Some(183),
        _ => None,
    }
}

fn elf_machine(b: &[u8], at: usize) -> Option<u16> {
    if b.len() < at + 64 || &b[at..at + 4] != b"\x7fELF" || b[at + 4] != 2 || b[at + 5] != 1 {
        return None;
    }
    Some(u16::from_le_bytes([b[at + 18], b[at + 19]]))
}

fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || from >= hay.len() {
        return None;
    }
    hay[from..].windows(needle.len()).position(|w| w == needle).map(|i| i + from)
}

fn markers(b: &[u8]) -> Vec<(String, String, String)> {
    let pre = b"K2_DAEMON_BUILD v=";
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(at) = find(b, pre, i) {
        i = at + 1;
        let rest = &b[at + pre.len()..];
        let take = |s: &[u8], ok: fn(u8) -> bool| -> usize { s.iter().take_while(|c| ok(**c)).count() };
        let mut n = take(rest, |c| c.is_ascii_digit() || c == b'.');
        if n == 0 {
            continue;
        }
        // A release candidate's `-rc.N`, as check-daemon-asset.py's and
        // k2sign.py's marker patterns read it.
        if let Some(rc) = rest[n..].strip_prefix(b"-rc.") {
            let d = take(rc, |c| c.is_ascii_digit());
            if d == 0 {
                continue;
            }
            n += 4 + d;
        }
        let v = &rest[..n];
        let Some(r) = rest[n..].strip_prefix(b" os=") else { continue };
        let n2 = take(r, |c| c.is_ascii_lowercase());
        if n2 == 0 {
            continue;
        }
        let os = &r[..n2];
        let Some(r2) = r[n2..].strip_prefix(b" arch=") else { continue };
        let n3 = take(r2, |c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_');
        if n3 == 0 || r2.get(n3) != Some(&b';') {
            continue;
        }
        let arch = &r2[..n3];
        let s = |x: &[u8]| String::from_utf8_lossy(x).into_owned();
        out.push((s(v), s(os), s(arch)));
    }
    out
}

/// Every problem with a daemon asset (empty = ok).
pub fn problems(b: &[u8], arch: &str, version: &str) -> Vec<String> {
    problems_with(b, arch, version, FIRST_RECORDED_VERSION)
}

/// [`problems`] against a given first recorded version, with the helpers'
/// own lines ([`REQUIRED_FROM`]) (tests; the signer always passes
/// [`FIRST_RECORDED_VERSION`]).
pub fn problems_with(b: &[u8], arch: &str, version: &str, first_recorded: &str) -> Vec<String> {
    problems_at(b, arch, version, first_recorded, REQUIRED_FROM)
}

/// [`problems_with`] against given helper lines too: `&[]` requires every
/// helper of the list (the release dry run's `--require-records`: this
/// tree's own daemon embeds them all, whatever the constants say).
pub fn problems_at(b: &[u8], arch: &str, version: &str, first_recorded: &str, required_from: &[(&str, &str)]) -> Vec<String> {
    let Some(machine) = machine_of(arch) else {
        return vec![format!("unknown arch {arch:?}")];
    };
    let mut p = Vec::new();
    match elf_machine(b, 0) {
        None => p.push("not an ELF64 little-endian file".to_string()),
        Some(m) if m != machine => p.push(format!("ELF machine {m}, expected {machine} ({arch})")),
        _ => {}
    }
    let ms = markers(b);
    if ms.len() != 1 {
        p.push(format!("expected exactly one K2_DAEMON_BUILD marker, found {}", ms.len()));
    } else {
        let (v, os, a) = &ms[0];
        if v != version {
            p.push(format!("built as v{v}, release is v{version}"));
        }
        if os != "linux" || a != arch {
            p.push(format!("marker says os={os} arch={a}, expected linux {arch}"));
        }
    }
    for f in TEST_FLAGS {
        if find(b, f, 0).is_some() {
            p.push(format!("carries {} (a test build) — refusing to sign", String::from_utf8_lossy(f)));
        }
    }
    p.extend(helper_problems(b, &elf_programs(b, machine), HELPERS_LINUX, "linux", version, first_recorded, required_from, |_| {
        format!("does not embed k2-ptyd (no embedded {arch} ELF whose sha256 the daemon carries; P84)")
    }));
    p.extend(linux_payload_problems(b));
    p
}

/// A `K2_EMBED` payload inside a Linux daemon (the `__K2EMBED` scheme is
/// macOS-only; a Linux daemon names its helpers in its records): a
/// `K2_EMBED_V1`/`K2_EMBED_V2` magic followed by its own version, flags 0,
/// an entry count in range and a total length inside the file (the bare
/// magic, as the k2-embed reader's own constant, is not one).
/// check-daemon-asset.py's and compute_release.py's linux_payload_problems,
/// word for word.
pub fn linux_payload_problems(b: &[u8]) -> Vec<String> {
    let mut p = Vec::new();
    for ver in [1u32, 2] {
        let magic = format!("K2_EMBED_V{ver}\0");
        let mut i = 0;
        while let Some(at) = find(b, magic.as_bytes(), i) {
            i = at + 1;
            let Some(h) = b.get(at + 12..at + 32) else { continue };
            let u32_at = |o: usize| u32::from_le_bytes([h[o], h[o + 1], h[o + 2], h[o + 3]]);
            let (version, flags, count) = (u32_at(0), u32_at(4), u32_at(8));
            let total = u64::from_le_bytes([h[12], h[13], h[14], h[15], h[16], h[17], h[18], h[19]]);
            let count_ok = if ver == 1 { count == 2 } else { (1..=16).contains(&count) };
            if version == ver && flags == 0 && count_ok && total >= 32 && total <= (b.len() - at) as u64 {
                p.push(format!(
                    "carries a K2_EMBED_V{ver} payload at offset {at}: a Linux daemon names its helpers in K5_HELPER_REC records only (__K2EMBED is macOS-only)"
                ));
            }
        }
    }
    p
}

/// An embedded program: where it starts, its length and its sha256 hex.
#[derive(Clone, Debug)]
pub struct Program {
    pub at: usize,
    pub len: usize,
    pub sha256: String,
}

/// Every ELF64 little-endian program of `machine` inside `b` after offset 0
/// whose sha256 hex `b` also carries. Its length is read from its own
/// header (section headers sit at the end of a linked ELF); a program whose
/// hash the daemon doesn't carry is ignored.
pub fn elf_programs(b: &[u8], machine: u16) -> Vec<Program> {
    let mut out = Vec::new();
    let mut i = 1;
    while let Some(at) = find(b, b"\x7fELF", i) {
        i = at + 1;
        if elf_machine(b, at) != Some(machine) {
            continue;
        }
        let shoff = u64::from_le_bytes(b[at + 0x28..at + 0x30].try_into().unwrap_or([0; 8]));
        let shentsize = u16::from_le_bytes([b[at + 0x3A], b[at + 0x3B]]) as u64;
        let shnum = u16::from_le_bytes([b[at + 0x3C], b[at + 0x3D]]) as u64;
        let size = shoff.saturating_add(shentsize * shnum);
        if size > 4096 && size <= (b.len() - at) as u64 {
            let sha = crate::ctx::sha256_hex(&b[at..at + size as usize]);
            if find(b, sha.as_bytes(), 0).is_some() {
                out.push(Program { at, len: size as usize, sha256: sha });
            }
        }
    }
    out
}

/// A parsed `K5_HELPER_REC v=<n> name=<name> sha256=<hex>;` record.
#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub v: String,
    pub name: String,
    pub sha256: String,
}

fn is_name(c: u8) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-'
}

/// Every record in `b`, and how many `K5_HELPER_REC ` starts are not one.
pub fn records(b: &[u8]) -> (Vec<Record>, usize) {
    let pre = b"K5_HELPER_REC ";
    let (mut out, mut bad) = (Vec::new(), 0);
    let mut i = 0;
    while let Some(at) = find(b, pre, i) {
        i = at + 1;
        let parse = || -> Option<Record> {
            let r = b[at + pre.len()..].strip_prefix(b"v=")?;
            let n = r.iter().take_while(|c| c.is_ascii_digit()).count();
            let (v, r) = (&r[..n], r[n..].strip_prefix(b" name=")?);
            let m = r.iter().take_while(|c| is_name(**c)).count();
            let (name, r) = (&r[..m], r[m..].strip_prefix(b" sha256=")?);
            let h = r.iter().take_while(|c| matches!(**c, b'0'..=b'9' | b'a'..=b'f')).count();
            if n == 0 || m == 0 || m > 32 || h != 64 || r.get(64) != Some(&b';') {
                return None;
            }
            let s = |x: &[u8]| String::from_utf8_lossy(x).into_owned();
            Some(Record { v: s(v), name: s(name), sha256: s(&r[..64]) })
        };
        match parse() {
            Some(rec) => out.push(rec),
            None => bad += 1,
        }
    }
    (out, bad)
}

/// Every `K5HELPER:` in `b`: its offset, its end (just past a well-formed
/// mark's NUL, or past `K5HELPER:` for any other: a mark is a helper's own
/// only when it ends inside that helper), and the name when it is a
/// well-formed `K5HELPER:v1:<name>` NUL-ended mark.
pub fn marks(b: &[u8]) -> Vec<(usize, usize, Option<String>)> {
    let pre = b"K5HELPER:";
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(at) = find(b, pre, i) {
        i = at + 1;
        let name = b[at + pre.len()..].strip_prefix(b"v1:").and_then(|r| {
            let n = r.iter().take_while(|c| is_name(**c)).count();
            (n > 0 && n <= 32 && r.get(n) == Some(&0)).then(|| String::from_utf8_lossy(&r[..n]).into_owned())
        });
        let end = match &name {
            Some(n) => at + pre.len() + 3 + n.len() + 1,
            None => at + pre.len(),
        };
        out.push((at, end, name));
    }
    out
}

/// One pre-release identifier: numeric ones sort numerically and below
/// alphanumeric ones (the variant order), as semver orders them.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum PreId {
    Num(u64),
    Alnum(String),
}

/// A version's sort key: (major, minor, patch), whether it is a release
/// (a pre-release sorts below), its pre-release identifiers.
type VersionKey = ((u64, u64, u64), bool, Vec<PreId>);

/// A sortable key for major.minor.patch with an optional pre-release
/// (`-rc.1`) and build (`+x`) suffix: a pre-release below its release, a
/// shorter pre-release below a longer one it begins. None for anything else.
fn parse_version(v: &str) -> Option<VersionKey> {
    let ok_id = |x: &str| !x.is_empty() && x.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-');
    let v = match v.split_once('+') {
        Some((core, build)) if build.split('.').all(ok_id) => core,
        Some(_) => return None,
        None => v,
    };
    let (core, pre) = match v.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (v, None),
    };
    let num = |x: &str| -> Option<u64> {
        (!x.is_empty() && x.len() <= 18 && x.bytes().all(|c| c.is_ascii_digit()) && (x == "0" || !x.starts_with('0'))).then(|| x.parse().ok())?
    };
    let mut it = core.split('.');
    let t = (num(it.next()?)?, num(it.next()?)?, num(it.next()?)?);
    if it.next().is_some() {
        return None;
    }
    let Some(pre) = pre else { return Some((t, true, Vec::new())) };
    let mut ids = Vec::new();
    for p in pre.split('.') {
        if !ok_id(p) {
            return None;
        }
        if p.bytes().all(|c| c.is_ascii_digit()) {
            ids.push(PreId::Num(if p.len() <= 18 { p.parse().ok()? } else { return None }));
        } else {
            ids.push(PreId::Alnum(p.to_string()));
        }
    }
    Some((t, false, ids))
}

/// Whether `version` is below `first_recorded` ([`parse_version`]'s order).
/// A first recorded version that isn't one (the placeholder) has nothing
/// below it: every daemon must name its helpers. A version that doesn't
/// parse counts as new: records required.
pub fn older_than(version: &str, first_recorded: &str) -> bool {
    match (parse_version(version), parse_version(first_recorded)) {
        (Some(v), Some(f)) => v < f,
        _ => false,
    }
}

/// The test builds that must never be an embedded helper, each looked for in
/// that helper's bytes only ([`helper_test_build`]).
const HELPER_TEST_BUILDS: [(&str, &[u8], &str); 2] = [
    ("pane", b"PANE_STUB_DRIVER_TEST_BUILD_7f3a91", "a stub-driver test build of the agent pane"),
    ("export", b"K2_EXPORT_TEST_HOSTILE_ENABLED", "a test-hostile build of k2-export"),
];

/// Why the embedded helper `short` (ptyd, export, deskd, pane), read in its
/// own bytes only, is a test build, or None: a stub-driver agent pane or a
/// test-hostile k2-export. Never the whole daemon: k2-core, inside it,
/// defines the pane's stub marker. (The Python checkers' helper_test_build,
/// word for word.)
pub fn helper_test_build(short: &str, label: &str, body: &[u8]) -> Option<String> {
    HELPER_TEST_BUILDS.iter().find(|(name, flag, _)| *name == short && find(body, flag, 0).is_some()).map(|(_, flag, what)| {
        format!("{label}: the embedded program is {what} ({}), refusing to sign", String::from_utf8_lossy(flag))
    })
}

/// The helper checks shared by all five checkers (the same rules and words
/// in check-daemon-asset.py, compute_release.py and k2sign.py; the bash in
/// linux-ptyd-embed.sh checks the files it embedded). `programs` are the
/// embedded programs whose hash the daemon carries; `expected` is the
/// platform's helper list. With no record at all, a daemon below
/// `first_recorded` gets `legacy(programs)`'s check instead (None = ok).
/// A helper in `required_from` is only required at or above its version
/// (below it, one that is embedded is checked like the others).
#[allow(clippy::too_many_arguments)]
pub fn helper_problems(
    b: &[u8],
    programs: &[Program],
    expected: &[&str],
    platform: &str,
    version: &str,
    first_recorded: &str,
    required_from: &[(&str, &str)],
    legacy: impl Fn(&[Program]) -> String,
) -> Vec<String> {
    let mut p = Vec::new();
    let (recs, bad) = records(b);
    if recs.is_empty() && bad == 0 && older_than(version, first_recorded) {
        if programs.is_empty() {
            p.push(legacy(programs));
        }
        return p;
    }
    if bad > 0 {
        p.push(format!("{bad} K5_HELPER_REC record(s) not of the form K5_HELPER_REC v=1 name=<name> sha256=<64 hex>;"));
    }
    if recs.is_empty() {
        p.push(format!("carries no K5_HELPER_REC records: a daemon at v{version} must name every embedded helper ({})", expected.join(", ")));
    }
    let mut named: Vec<&Record> = Vec::new();
    for r in &recs {
        if r.v != "1" {
            p.push(format!("a K5_HELPER_REC record for {} is format v{}, this checker reads v1", r.name, r.v));
        } else if !expected.contains(&r.name.as_str()) {
            p.push(format!("extra record: {} is not a helper the {platform} daemon embeds ({})", r.name, expected.join(", ")));
        } else if named.iter().any(|n| n.name == r.name) {
            p.push(format!("extra record: two records name {}", r.name));
        } else {
            named.push(r);
        }
    }
    if !recs.is_empty() {
        for want in expected {
            let not_yet = required_from.iter().any(|(n, from)| n == want && older_than(version, from));
            if !not_yet && !named.iter().any(|n| n.name == *want) {
                p.push(format!("missing: no record for k2-{want}"));
            }
        }
    }
    let all = marks(b);
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for r in &named {
        let Some(prog) = programs.iter().find(|x| x.sha256 == r.sha256) else {
            p.push(format!("k2-{}: no embedded program has the recorded sha256 {}…", r.name, &r.sha256[..12]));
            continue;
        };
        ranges.push((prog.at, prog.at + prog.len));
        let end = prog.at + prog.len;
        if let Some(why) = helper_test_build(&r.name, &format!("k2-{}", r.name), b.get(prog.at..end).unwrap_or_default()) {
            p.push(why);
        }
        let inside: Vec<Option<&String>> =
            all.iter().filter(|(at, _, _)| *at >= prog.at && *at < end).map(|(_, e, n)| n.as_ref().filter(|_| *e <= end)).collect();
        match inside.as_slice() {
            [Some(n)] if **n == r.name => {}
            [Some(n)] => p.push(format!("k2-{}: the embedded program is marked k2-{n} (swapped or mislabelled)", r.name)),
            [None] => p.push(format!("k2-{}: the embedded program's name mark is not a K5HELPER v1 mark", r.name)),
            more => p.push(format!("k2-{}: the embedded program carries {} name marks, not exactly one", r.name, more.len())),
        }
    }
    for prog in programs {
        if !recs.iter().any(|r| r.sha256 == prog.sha256) {
            p.push(format!("an embedded program (sha256 {}…) whose hash the daemon carries has no record", &prog.sha256[..12]));
        }
    }
    for (at, _, _) in &all {
        if !ranges.iter().any(|(s, e)| at >= s && at < e) {
            p.push(format!("the daemon's own bytes hold a helper name mark at offset {at}, outside every recorded helper"));
        }
    }
    p
}

/// The versions in every `K5_CLI_VERSION=<v>` NUL-ended mark.
fn k5_marks(b: &[u8]) -> Vec<String> {
    let pre = b"K5_CLI_VERSION=";
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(at) = find(b, pre, i) {
        i = at + 1;
        let rest = &b[at + pre.len()..];
        let n = rest.iter().take_while(|c| c.is_ascii_alphanumeric() || matches!(**c, b'.' | b'+' | b'-')).count();
        if n > 0 && rest.get(n) == Some(&0) {
            out.push(String::from_utf8_lossy(&rest[..n]).into_owned());
        }
    }
    out
}

/// Every problem with a k5-cli asset (empty = ok).
pub fn k5_problems(b: &[u8], arch: &str, version: &str) -> Vec<String> {
    let Some(machine) = machine_of(arch) else {
        return vec![format!("unknown arch {arch:?}")];
    };
    let mut p = Vec::new();
    match elf_machine(b, 0) {
        None => p.push("not an ELF64 little-endian file".to_string()),
        Some(m) if m != machine => p.push(format!("ELF machine {m}, expected {machine} ({arch})")),
        _ => {}
    }
    let mut marks = k5_marks(b);
    marks.sort();
    marks.dedup();
    if marks.is_empty() {
        p.push("carries no K5_CLI_VERSION mark".to_string());
    } else if marks != [version] {
        p.push(format!("carries version {}, release is v{version}", marks.join(", ")));
    }
    p
}

/// Refuse a daemon or k5-cli asset with any problem.
pub fn check(asset: &str, b: &[u8], version: &str) -> R<()> {
    let ps = if let Some(arch) = daemon_arch(asset) {
        problems(b, arch, version)
    } else if let Some(arch) = k5_arch(asset) {
        k5_problems(b, arch, version)
    } else {
        return Ok(());
    };
    if !ps.is_empty() {
        return refused(format!("{asset}: {}", ps.join("; ")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn elf(machine: u16, size: usize) -> Vec<u8> {
        let mut h = vec![0u8; 64];
        h[..4].copy_from_slice(b"\x7fELF");
        h[4] = 2;
        h[5] = 1;
        h[6] = 1;
        h[18..20].copy_from_slice(&machine.to_le_bytes());
        h[0x28..0x30].copy_from_slice(&((size - 128) as u64).to_le_bytes());
        h[0x3A..0x3C].copy_from_slice(&64u16.to_le_bytes());
        h[0x3C..0x3E].copy_from_slice(&2u16.to_le_bytes());
        h.resize(size, 0xA5);
        h
    }

    /// A helper ELF of `size` bytes filled with `fill`, carrying `marks`.
    fn helper(machine: u16, fill: u8, marks: &[&str]) -> Vec<u8> {
        let mut h = elf(machine, 8192);
        for x in h[64..8192 - 128].iter_mut() {
            *x = fill;
        }
        for (i, m) in marks.iter().enumerate() {
            let t = format!("K5HELPER:v1:{m}\0");
            h[256 + 64 * i..256 + 64 * i + t.len()].copy_from_slice(t.as_bytes());
        }
        h
    }

    fn helpers() -> Vec<(&'static str, Vec<u8>)> {
        vec![
            ("ptyd", helper(62, 0x51, &["ptyd"])),
            ("export", helper(62, 0x52, &["export"])),
            ("deskd", helper(62, 0x53, &["deskd"])),
            ("pane", helper(62, 0x54, &["pane"])),
        ]
    }

    /// A daemon embedding `parts` (each helper's bytes, recorded under the
    /// name given) plus `extra` raw bytes, with its build marker.
    fn shaped(version: &str, parts: &[(&str, Vec<u8>)], records: bool, extra: &[u8]) -> Vec<u8> {
        let mut b = elf(62, 4096);
        for (_, h) in parts {
            b.extend_from_slice(h);
        }
        for (n, h) in parts {
            if records {
                b.extend_from_slice(format!("K5_HELPER_REC v=1 name={n} sha256={};", crate::ctx::sha256_hex(h)).as_bytes());
            } else {
                b.extend_from_slice(crate::ctx::sha256_hex(h).as_bytes());
            }
        }
        b.extend_from_slice(extra);
        b.extend_from_slice(format!("\0K2_DAEMON_BUILD v={version} os=linux arch=x86_64;").as_bytes());
        b
    }

    /// This release's daemon shape: ptyd, export, deskd and the pane, named and hashed.
    fn daemon(version: &str) -> Vec<u8> {
        shaped(version, &helpers(), true, b"")
    }

    /// k2sign-s3b.sh's `mkset` shape: one embedded ptyd and its hash, no records.
    fn legacy(version: &str) -> Vec<u8> {
        shaped(version, &helpers()[..1], false, b"")
    }

    fn refused_with(b: &[u8], first: &str, want: &str) {
        let p = problems_with(b, "x86_64", "0.47.1", first);
        assert!(p.iter().any(|x| x.contains(want)), "want {want:?} in {p:?}");
    }

    #[test]
    fn a_real_shaped_daemon_passes_and_wrong_ones_fail() {
        let d = daemon("0.47.1");
        assert!(problems(&d, "x86_64", "0.47.1").is_empty(), "{:?}", problems(&d, "x86_64", "0.47.1"));
        assert!(problems(&d, "x86_64", "0.47.2").iter().any(|p| p.contains("built as v0.47.1")));
        assert!(problems(&d, "aarch64", "0.47.1").iter().any(|p| p.contains("ELF machine 62")));
        let mut t = d.clone();
        t.extend_from_slice(b"K2_NODE_TEST_KEYS_ENABLED");
        assert!(problems(&t, "x86_64", "0.47.1").iter().any(|p| p.contains("test build")));
        // A daemon built with k2-core's test-util (by `cargo test`).
        let mut tb = d.clone();
        tb.extend_from_slice(b"\0K2_DAEMON_TEST_BUILD_ENABLED\0");
        let ps = problems(&tb, "x86_64", "0.47.1");
        assert_eq!(ps, vec!["carries K2_DAEMON_TEST_BUILD_ENABLED (a test build) — refusing to sign".to_string()], "{ps:?}");
        assert!(check("k2-daemon-linux-x86_64", &tb, "0.47.1").is_err());
        let mut two = d.clone();
        two.extend_from_slice(b"\0K2_DAEMON_BUILD v=0.47.1 os=linux arch=x86_64;");
        assert!(problems(&two, "x86_64", "0.47.1").iter().any(|p| p.contains("found 2")));
        let no_ptyd = {
            let mut b = elf(62, 4096);
            b.extend_from_slice(b"\0K2_DAEMON_BUILD v=0.47.1 os=linux arch=x86_64;");
            b
        };
        assert!(problems_with(&no_ptyd, "x86_64", "0.47.1", "0.47.1").iter().any(|p| p.contains("carries no K5_HELPER_REC records")));
        assert!(problems_with(&no_ptyd, "x86_64", "0.47.1", "0.47.2").iter().any(|p| p.contains("does not embed k2-ptyd")));
        assert!(check("k2-daemon-linux-x86_64", &d, "0.47.1").is_ok());
        assert!(check("acme", b"anything", "1.0.0").is_ok());
    }

    /// The `__K2EMBED` scheme is macOS-only: a Linux daemon carrying a
    /// K2_EMBED payload is refused; the bare magic (the reader's constant)
    /// is not a payload.
    #[test]
    fn a_linux_daemon_carrying_a_k2embed_payload_is_refused() {
        let header = |ver: u32, count: u32, total: u64| -> Vec<u8> {
            let mut h = format!("K2_EMBED_V{ver}\0").into_bytes();
            for x in [ver, 0, count] {
                h.extend_from_slice(&x.to_le_bytes());
            }
            h.extend_from_slice(&total.to_le_bytes());
            h
        };
        for (ver, count) in [(1, 2), (2, 3)] {
            let b = shaped("0.47.1", &helpers(), true, &header(ver, count, 32));
            let p = problems_with(&b, "x86_64", "0.47.1", "0.0.1");
            assert_eq!(p.len(), 1, "{p:?}");
            assert!(p[0].starts_with(&format!("carries a K2_EMBED_V{ver} payload at offset ")) && p[0].ends_with("(__K2EMBED is macOS-only)"), "{p:?}");
        }
        for not_one in [b"K2_EMBED_V1\0K2_EMBED_V2\0".to_vec(), header(1, 3, 32), header(2, 0, 32), header(2, 3, 1 << 40)] {
            let p = problems_with(&shaped("0.47.1", &helpers(), true, &not_one), "x86_64", "0.47.1", "0.0.1");
            assert!(p.is_empty(), "{p:?}");
        }
    }

    #[test]
    fn every_helper_is_named_and_hashed() {
        let h = helpers();
        let (ptyd, export, deskd) = (h[0].1.clone(), h[1].1.clone(), h[2].1.clone());
        // Two helpers swapped: each record names the other's bytes.
        let swapped = shaped("0.47.1", &[("ptyd", export.clone()), ("export", ptyd.clone()), ("deskd", deskd.clone())], true, b"");
        refused_with(&swapped, "0.0.1", "k2-ptyd: the embedded program is marked k2-export (swapped or mislabelled)");
        refused_with(&swapped, "0.0.1", "k2-export: the embedded program is marked k2-ptyd (swapped or mislabelled)");
        // One dropped (helper and record).
        let dropped = shaped("0.47.1", &h[..2], true, b"");
        refused_with(&dropped, "0.0.1", "missing: no record for k2-deskd");
        // An unknown extra one, and a second record for one name.
        let mut parts = h.clone();
        parts.push(("stray", helper(62, 0x56, &["stray"])));
        refused_with(&shaped("0.47.1", &parts, true, b""), "0.0.1", "extra record: stray is not a helper the linux daemon embeds (ptyd, export, deskd, pane)");
        let dup = shaped("0.47.1", &h, true, format!("K5_HELPER_REC v=1 name=ptyd sha256={};", crate::ctx::sha256_hex(&ptyd)).as_bytes());
        refused_with(&dup, "0.0.1", "extra record: two records name ptyd");
        // A mark that doesn't match its record (a ptyd built as export).
        let pane = h[3].1.clone();
        let mislabelled = shaped("0.47.1", &[("ptyd", helper(62, 0x51, &["export"])), ("export", export.clone()), ("deskd", deskd.clone()), ("pane", pane.clone())], true, b"");
        refused_with(&mislabelled, "0.0.1", "k2-ptyd: the embedded program is marked k2-export");
        // A wrong hash: the record names bytes that aren't embedded.
        let mut wrong = daemon("0.47.1");
        let sha = crate::ctx::sha256_hex(&deskd);
        let at = find(&wrong, format!("name=deskd sha256={sha}").as_bytes(), 0).unwrap() + "name=deskd sha256=".len();
        wrong[at..at + 4].copy_from_slice(b"0000");
        refused_with(&wrong, "0.0.1", "k2-deskd: no embedded program has the recorded sha256 0000");
        // A helper carrying two marks, and one with none.
        let two = shaped("0.47.1", &[("ptyd", helper(62, 0x51, &["ptyd", "export"])), ("export", export.clone()), ("deskd", deskd.clone()), ("pane", pane.clone())], true, b"");
        refused_with(&two, "0.0.1", "k2-ptyd: the embedded program carries 2 name marks, not exactly one");
        let none = shaped("0.47.1", &[("ptyd", helper(62, 0x51, &[])), ("export", export.clone()), ("deskd", deskd.clone()), ("pane", pane.clone())], true, b"");
        refused_with(&none, "0.0.1", "k2-ptyd: the embedded program carries 0 name marks, not exactly one");
        // A mark in the daemon's own bytes, outside every helper.
        refused_with(&shaped("0.47.1", &h, true, b"K5HELPER:v1:ptyd\0"), "0.0.1", "the daemon's own bytes hold a helper name mark");
        // A program whose hash the daemon carries, with no record.
        let stray = helper(62, 0x55, &["stray"]);
        let mut extra = stray.clone();
        extra.extend_from_slice(crate::ctx::sha256_hex(&stray).as_bytes());
        refused_with(&shaped("0.47.1", &h, true, &extra), "0.0.1", "whose hash the daemon carries has no record");
        // A record that doesn't parse, or of another format.
        refused_with(&shaped("0.47.1", &h, true, b"K5_HELPER_REC v=1 name=ptyd sha256=abc;"), "0.0.1", "1 K5_HELPER_REC record(s) not of the form");
        refused_with(&shaped("0.47.1", &h, true, format!("K5_HELPER_REC v=2 name=pane sha256={};", "a".repeat(64)).as_bytes()), "0.0.1", "is format v2");
        // And the good one passes against every first recorded version.
        for first in ["0.0.1", "0.47.1", "0.47.2", FIRST_RECORDED_VERSION] {
            assert!(problems_with(&daemon("0.47.1"), "x86_64", "0.47.1", first).is_empty(), "{first}");
        }
    }

    /// The pane's own line (S2b-2): a daemon built between S2b-1's landing
    /// and S2b-2's carries records but no pane, and must still sign.
    #[test]
    fn the_pane_is_required_from_its_own_version() {
        let without = |v: &str| shaped(v, &helpers()[..3], true, b"");
        let line = &[("pane", "0.47.1")][..];
        let at = |b: &[u8], v: &str, line: &[(&str, &str)]| problems_at(b, "x86_64", v, "0.0.1", line);
        let missing = |p: &[String]| p.iter().any(|x| x == "missing: no record for k2-pane");
        // Between the two versions, no pane: passes; with one: passes too.
        assert!(at(&without("0.47.0"), "0.47.0", line).is_empty(), "{:?}", at(&without("0.47.0"), "0.47.0", line));
        assert!(at(&shaped("0.47.0", &helpers(), true, b""), "0.47.0", line).is_empty());
        // (The build marker takes digits and dots only, so only the helper verdict is read here.)
        assert!(!missing(&at(&without("0.47.1-rc.1"), "0.47.1-rc.1", line)), "a pre-release sorts below its release");
        // At or above it, no pane: refused.
        assert!(missing(&at(&without("0.47.1"), "0.47.1", line)), "{:?}", at(&without("0.47.1"), "0.47.1", line));
        assert!(missing(&at(&without("0.48.0"), "0.48.0", line)));
        // Below it, an embedded pane is still checked like any helper.
        let h = helpers();
        let swapped = shaped("0.47.0", &[h[0].clone(), h[1].clone(), h[2].clone(), ("pane", helper(62, 0x54, &["ptyd"]))], true, b"");
        assert!(at(&swapped, "0.47.0", line).iter().any(|x| x.contains("k2-pane: the embedded program is marked k2-ptyd")));
        // The other helpers keep their line: below it, deskd is still required.
        assert!(at(&shaped("0.47.0", &[h[0].clone(), h[1].clone(), h[3].clone()], true, b""), "0.47.0", line)
            .iter()
            .any(|x| x == "missing: no record for k2-deskd"));
        // The placeholder, and no line at all (--require-records): always required.
        assert!(missing(&at(&without("0.0.1"), "0.0.1", &[("pane", PLACEHOLDER)])));
        assert!(missing(&at(&without("0.0.1"), "0.0.1", &[])));
        // The signer's own constant: the placeholder until it is set at landing.
        assert!(pane_required_from_is_placeholder() || parse_version(PANE_REQUIRED_FROM).is_some(), "set it to a version: {PANE_REQUIRED_FROM}");
        assert_eq!(missing(&problems(&without("0.47.0"), "x86_64", "0.47.0")), !older_than("0.47.0", PANE_REQUIRED_FROM));
        assert_eq!(REQUIRED_FROM, &[("pane", PANE_REQUIRED_FROM)]);
    }

    /// The constants themselves, on either side of their line: v0.47.6 is
    /// released without the agent pane and without helper records, so it
    /// signs (one with records and no pane does too); v0.47.7 is the first
    /// that carries both, so one without either is refused.
    #[test]
    fn a_0_47_6_release_without_the_pane_signs_and_a_0_47_7_one_is_refused() {
        let no_pane = |v: &str| shaped(v, &helpers()[..3], true, b"");
        for (b, what) in [(legacy("0.47.6"), "no records"), (no_pane("0.47.6"), "records, no pane")] {
            let p = problems(&b, "x86_64", "0.47.6");
            assert!(p.is_empty(), "v0.47.6 with {what} signs: {p:?}");
        }
        let p = problems(&legacy("0.47.7"), "x86_64", "0.47.7");
        assert!(p.iter().any(|x| x.contains("carries no K5_HELPER_REC records: a daemon at v0.47.7")), "v0.47.7 with no records is refused: {p:?}");
        let p = problems(&no_pane("0.47.7"), "x86_64", "0.47.7");
        assert_eq!(p, ["missing: no record for k2-pane"], "v0.47.7 without the pane is refused");
        assert!(problems(&daemon("0.47.7"), "x86_64", "0.47.7").is_empty(), "v0.47.7 with every helper signs");
    }

    #[test]
    fn the_version_line() {
        // Below the first recorded version, no records: checked on its hash alone.
        assert!(problems_with(&legacy("0.47.0"), "x86_64", "0.47.0", "0.47.1").is_empty());
        // At it, no records: refused; an incomplete set: refused.
        let p = problems_with(&legacy("0.47.1"), "x86_64", "0.47.1", "0.47.1");
        assert!(p.iter().any(|x| x.contains("carries no K5_HELPER_REC records: a daemon at v0.47.1 must name every embedded helper")), "{p:?}");
        let incomplete = shaped("0.47.1", &helpers()[..2], true, b"");
        refused_with(&incomplete, "0.47.1", "missing: no record for k2-deskd");
        // Below it, records present: checked as records (an incomplete set is still refused).
        let p = problems_with(&shaped("0.47.0", &helpers()[..2], true, b""), "x86_64", "0.47.0", "0.47.1");
        assert!(p.iter().any(|x| x.contains("missing: no record for k2-deskd")), "{p:?}");
        // The placeholder: every daemon must name its helpers.
        assert!(first_recorded_is_placeholder() || parse_version(FIRST_RECORDED_VERSION).is_some(), "set it to a version: {FIRST_RECORDED_VERSION}");
        assert!(!older_than("0.0.1", PLACEHOLDER));
        assert!(older_than("0.46.9", "0.46.10") && !older_than("0.46.10", "0.46.10") && !older_than("1.0", "2.0.0"));
        // Pre-releases sort below their release; a version that won't parse is new.
        for (v, f, want) in [
            ("0.47.0-rc.1", "0.47.0", true),
            ("0.47.0", "0.47.0-rc.1", false),
            ("0.46.9-rc.2", "0.47.0", true),
            ("0.47.1-rc.1", "0.47.0", false),
            ("0.47.0-alpha", "0.47.0-beta", true),
            ("0.47.0-alpha", "0.47.0-alpha.1", true),
            ("0.47.0-alpha.1", "0.47.0-alpha", false),
            ("0.47.0-rc.2", "0.47.0-rc.10", true),
            ("0.47.0-1", "0.47.0-alpha", true),
            ("0.47.0+build.5", "0.47.0", false),
            ("0.46.9+build.5", "0.47.0", true),
            ("0.46.9.1", "0.47.0", false),
            ("v0.46.9", "0.47.0", false),
            ("01.2.3", "2.0.0", false),
            ("0.46.9-", "0.47.0", false),
            ("0.46.9-rc..1", "0.47.0", false),
        ] {
            assert_eq!(older_than(v, f), want, "{v} < {f}");
        }
        // Either side of the line with a pre-release, no records: its
        // `-rc.N` marker is read (release.sh <x.y.z-rc.N> --dry-run).
        let p = problems_with(&legacy("0.47.0-rc.1"), "x86_64", "0.47.0-rc.1", "0.47.0");
        assert!(p.is_empty(), "{p:?}");
        assert_eq!(markers(b"\0K2_DAEMON_BUILD v=0.47.7-rc.12 os=linux arch=x86_64;"), vec![("0.47.7-rc.12".to_string(), "linux".to_string(), "x86_64".to_string())]);
        for odd in ["0.47.7-rc. os", "0.47.7-rc os", "0.47.7-beta.1 os"] {
            assert!(markers(format!("K2_DAEMON_BUILD v={odd}=linux arch=x86_64;").as_bytes()).is_empty(), "{odd}");
        }
        let p = problems_with(&legacy("0.47.1-rc.1"), "x86_64", "0.47.1-rc.1", "0.47.0");
        assert!(p.iter().any(|x| x.contains("carries no K5_HELPER_REC records")), "{p:?}");
    }

    /// A helper's mark must end inside it (its NUL included): one at the
    /// helper's very end that borrows its NUL from the next byte is not its
    /// mark; the same mark ended inside the helper is.
    #[test]
    fn a_mark_must_end_inside_its_helper() {
        let at_end = |mark: &[u8]| -> Vec<u8> {
            let mut parts = helpers();
            let ptyd = &mut parts[0].1;
            let n = ptyd.len();
            ptyd[256..256 + 17].fill(0x51);
            ptyd[n - mark.len()..].copy_from_slice(mark);
            let mut b = elf(62, 4096);
            for (i, (_, h)) in parts.iter().enumerate() {
                b.extend_from_slice(h);
                if i == 0 {
                    b.push(0);
                }
            }
            for (name, h) in &parts {
                b.extend_from_slice(format!("K5_HELPER_REC v=1 name={name} sha256={};", crate::ctx::sha256_hex(h)).as_bytes());
            }
            b.extend_from_slice(b"\0K2_DAEMON_BUILD v=0.47.1 os=linux arch=x86_64;");
            b
        };
        let p = problems_with(&at_end(b"K5HELPER:v1:ptyd"), "x86_64", "0.47.1", "0.0.1");
        assert_eq!(p, ["k2-ptyd: the embedded program's name mark is not a K5HELPER v1 mark"]);
        let p = problems_with(&at_end(b"K5HELPER:v1:ptyd\0"), "x86_64", "0.47.1", "0.0.1");
        assert!(p.is_empty(), "{p:?}");
    }

    #[test]
    fn a_stub_pane_or_a_hostile_export_is_refused_in_its_own_bytes_only() {
        let with = |name: &str, flag: &[u8]| -> Vec<u8> {
            let mut parts = helpers();
            let h = &mut parts.iter_mut().find(|(n, _)| *n == name).unwrap().1;
            h[1024..1024 + flag.len()].copy_from_slice(flag);
            shaped("0.47.1", &parts, true, b"")
        };
        let p = problems_with(&with("pane", b"PANE_STUB_DRIVER_TEST_BUILD_7f3a91"), "x86_64", "0.47.1", "0.0.1");
        assert_eq!(p, ["k2-pane: the embedded program is a stub-driver test build of the agent pane (PANE_STUB_DRIVER_TEST_BUILD_7f3a91), refusing to sign"]);
        let p = problems_with(&with("export", b"K2_EXPORT_TEST_HOSTILE_ENABLED"), "x86_64", "0.47.1", "0.0.1");
        assert_eq!(p, ["k2-export: the embedded program is a test-hostile build of k2-export (K2_EXPORT_TEST_HOSTILE_ENABLED), refusing to sign"]);
        // The marker under another helper's name, or in the daemon's own
        // bytes (k2-core defines the stub marker), is not this refusal's.
        assert!(problems_with(&with("deskd", b"PANE_STUB_DRIVER_TEST_BUILD_7f3a91"), "x86_64", "0.47.1", "0.0.1").is_empty());
        let own = shaped("0.47.1", &helpers(), true, b"\0PANE_STUB_DRIVER_TEST_BUILD_7f3a91\0K2_EXPORT_TEST_HOSTILE_ENABLED\0");
        let p = problems_with(&own, "x86_64", "0.47.1", "0.0.1");
        assert!(p.is_empty(), "{p:?}");
    }

    fn k5(machine: u16, marks: &[&str]) -> Vec<u8> {
        let mut b = elf(machine, 4096);
        for m in marks {
            b.extend_from_slice(format!("K5_CLI_VERSION={m}\0").as_bytes());
        }
        b
    }

    #[test]
    fn a_real_shaped_k5_cli_passes_and_wrong_ones_fail() {
        let good = k5(62, &["0.47.1", "0.47.1"]);
        assert!(k5_problems(&good, "x86_64", "0.47.1").is_empty(), "{:?}", k5_problems(&good, "x86_64", "0.47.1"));
        assert!(check("k5-cli-linux-x86_64", &good, "0.47.1").is_ok());
        assert!(check("k5-cli-linux-aarch64", &k5(183, &["0.47.1"]), "0.47.1").is_ok());
        let e = |asset: &str, b: &[u8], v: &str| match check(asset, b, v) {
            Err(crate::Fail::Refused(m)) => m,
            other => panic!("{asset}: expected a refusal, got {other:?}"),
        };
        assert_eq!(e("k5-cli-linux-x86_64", &good, "0.47.2"), "k5-cli-linux-x86_64: carries version 0.47.1, release is v0.47.2");
        assert_eq!(e("k5-cli-linux-aarch64", &good, "0.47.1"), "k5-cli-linux-aarch64: ELF machine 62, expected 183 (aarch64)");
        assert_eq!(e("k5-cli-linux-x86_64", &k5(62, &[]), "0.47.1"), "k5-cli-linux-x86_64: carries no K5_CLI_VERSION mark");
        assert_eq!(e("k5-cli-linux-x86_64", &k5(62, &["0.47.1", "0.47.0"]), "0.47.1"), "k5-cli-linux-x86_64: carries version 0.47.0, 0.47.1, release is v0.47.1");
        let mut not_elf = good.clone();
        not_elf[0] = b'#';
        assert_eq!(e("k5-cli-linux-x86_64", &not_elf, "0.47.1"), "k5-cli-linux-x86_64: not an ELF64 little-endian file");
        // A mark without its NUL is not a mark (build.rs always ends it with one).
        let mut open_mark = elf(62, 4096);
        open_mark.extend_from_slice(b"K5_CLI_VERSION=0.47.1");
        assert_eq!(e("k5-cli-linux-x86_64", &open_mark, "0.47.1"), "k5-cli-linux-x86_64: carries no K5_CLI_VERSION mark");
        // The daemon's checks never pass a k5-cli, nor k5-cli's a daemon.
        assert!(check("k2-daemon-linux-x86_64", &good, "0.47.1").is_err());
        assert!(check("k5-cli-linux-x86_64", &daemon("0.47.1"), "0.47.1").is_err());
    }
}
