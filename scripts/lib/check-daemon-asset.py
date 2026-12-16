#!/usr/bin/env python3
"""Byte checks on a Linux k2-daemon release asset before z3mbpZ signs it.

Usage: check-daemon-asset.py [--require-records] <file> <arch> <version>
       check-daemon-asset.py --test-flags <file>
       check-daemon-asset.py --macos-payload [--require-records] <file> <version>

Used by scripts/sign-daemon.sh and, as the
pinned copy, by k2sign. Exit 0 and one summary line when every check
passes; exit 1 and one line per problem otherwise. Checks:

- an ELF64 little-endian file for <arch> (x86_64 = EM_X86_64, aarch64 =
  EM_AARCH64);
- exactly one build marker `K2_DAEMON_BUILD v=<version> os=linux
  arch=<arch>;` (crates/k2-daemon/src/main.rs);
- no test-keys or test-pins flag from any K2 crate, and no test-build flag
  (`K2_DAEMON_TEST_BUILD_ENABLED`: k2-core's `test-util`, which only
  dev-dependencies turn on, so a daemon built by `cargo test` carries it);
- every embedded helper named and hashed (crates/k2-daemon/build.rs):
  exactly one record `K5_HELPER_REC v=1 name=<name> sha256=<hex>;` per helper
  of HELPERS_LINUX, each naming an embedded ELF for the same arch with that
  sha256 whose own bytes hold exactly one `K5HELPER:v1:<name>` NUL-ended
  mark of the same name (the helper's main.rs). Refused: a missing or extra
  record, a hash no embedded ELF has, a mark that names another helper or
  two marks, an embedded ELF whose hash the daemon carries but no record
  names, and a mark in the daemon's own bytes. A mark is a helper's own
  only when it ends (its NUL included) inside that helper. An embedded
  ELF's length is read from its own header (section headers sit at the end
  of a linked ELF); one whose hash the daemon doesn't carry is ignored.
- no K2_EMBED payload (linux_payload_problems: the __K2EMBED scheme is
  macOS-only; a Linux daemon names its helpers in records);
- a daemon below FIRST_RECORDED_VERSION with no records (an already
  trusted release) is checked on its hash: k2-ptyd embedded, an ELF for
  the arch whose sha256 hex the daemon carries.
  --require-records checks it as one at or above it (the release dry run:
  this tree's own daemon must pass whatever the constant says).
- a helper added after the records began has its own line (REQUIRED_FROM):
  the pane is required from PANE_REQUIRED_FROM, allowed but not required
  below it (a daemon built between the two landings embeds none).
  --require-records requires it too.

`--test-flags <file>` runs only the test-flag check, on any file (k2sign's
macOS daemon check uses it, so both platforms refuse from this one list).

`--macos-payload <file> <version>` checks a standalone macOS daemon packed
by k2-embed-pack in its `__K2EMBED,__payload` section (payload_problems;
crates/k2-embed/src/format.rs), as k2sign.py's mac_daemon_helpers does:
read strictly (V1 or V2, V2's manifest digest, every entry's sha256), the
set pinned per version (K2_EMBED_V1 {k2-ptyd, k2-export} only below
PANE_REQUIRED_FROM, K2_EMBED_V2 exactly {k2-export, k2-ptyd, k5-agent}),
each entry carrying its own one name mark (ending inside it), no mark
outside them, and no K5_HELPER_REC record anywhere (records are
Linux-only: a macOS daemon names its helpers in its payload alone). A
daemon without the section is refused. --require-records: the pane and the
marks whatever the constants say (tests/release/own-daemon-checkers.sh).

The same rules, in the same words, are in crates/k2-signer/src/k2daemon.rs,
scripts/ci/compute_release.py and scripts/k2sign/k2sign.py (the macOS
daemon); scripts/linux-ptyd-embed.sh checks the files a build embedded.
The OAuth check needs the real client values and stays in shell
(assert_daemon_oauth_not_placeholder).
"""

import hashlib
import re
import struct
import sys

MACHINES = {"x86_64": 62, "aarch64": 183}
TEST_FLAGS = (
    b"K2_ROOT_HELPER_TEST_KEYS_ENABLED",
    b"K2_NODE_TEST_KEYS_ENABLED",
    b"K2_APP_ENGINE_TEST_KEYS_ENABLED",
    b"K2_SEW_TEST_PINS_ENABLED",
    b"K2_DAEMON_TEST_BUILD_ENABLED",
)
# The test builds that must never be an embedded helper, each looked for in
# that helper's bytes only (helper_test_build).
HELPER_TEST_BUILDS = (
    ("pane", b"PANE_STUB_DRIVER_TEST_BUILD_7f3a91", "a stub-driver test build of the agent pane"),
    ("export", b"K2_EXPORT_TEST_HOSTILE_ENABLED", "a test-hostile build of k2-export"),
)
MARKER = re.compile(rb"K2_DAEMON_BUILD v=([0-9.]+(?:-rc\.[0-9]+)?) os=([a-z]+) arch=([a-z0-9_]+);")
# K2_HELPERS_BEGIN: the helpers a Linux daemon names in its K5_HELPER_REC
# records (records are Linux-only; the macOS daemon's payload sets are
# K2_EMBED_SETS below). Inline in
# each of the five checkers (k2daemon.rs, this file, compute_release.py,
# linux-ptyd-embed.sh, k2sign.py), which are pinned one by one and run
# isolated; tests/release/embedded-helpers.sh fails when they differ.
HELPERS_LINUX = ("ptyd", "export", "deskd", "pane")
# K2_HELPERS_END
# The first daemon version whose build writes the helper records (K2 sets
# it in the landing commit, the same in k2daemon.rs and k2sign.py). The
# placeholder reads as "every daemon must name its helpers"; k2sign's
# install.sh refuses to install it.
FIRST_RECORDED_VERSION = "SET-AT-LANDING"
# The first daemon version that must embed the agent pane (K2 sets it in
# S2b-2's landing commit, the same in k2daemon.rs and k2sign.py). Below it a
# pane may be embedded (and is then checked) but need not be. The
# placeholder reads as "every daemon must embed the pane"; install.sh
# refuses to install it.
PANE_REQUIRED_FROM = "SET-AT-LANDING"
# Each helper with its own version line (ptyd, export and deskd have none:
# they are required on every daemon that carries records).
REQUIRED_FROM = (("pane", PANE_REQUIRED_FROM),)
RECORD = re.compile(rb"K5_HELPER_REC v=([0-9]+) name=([a-z0-9-]{1,32}) sha256=([0-9a-f]{64});")
MARK = re.compile(rb"K5HELPER:v1:([a-z0-9-]{1,32})\x00")
# K2_EMBED_SETS_BEGIN: the standalone macOS daemon's __K2EMBED payload
# (packed by k2-embed-pack; crates/k2-embed/src/format.rs), the one way a macOS
# daemon names its helpers (--macos-payload; records are Linux-only:
# MACOS_RECORDS). The same in this file and k2sign.py;
# tests/release/embedded-helpers.sh fails when they differ. Each payload
# name maps to one of HELPERS_MACOS. K2_EMBED_V1 is the fixed pair (no pane: a
# daemon below PANE_REQUIRED_FROM); K2_EMBED_V2 is exactly the set with
# the agent pane. Anything else is refused.
EMBED_NAMES = (("k2-ptyd", "ptyd"), ("k2-export", "export"), ("k5-agent", "pane"))
EMBED_SET_V1 = ("k2-export", "k2-ptyd")
EMBED_SET_V2 = ("k2-export", "k2-ptyd", "k5-agent")
HELPERS_MACOS = tuple(short for _, short in EMBED_NAMES)
MACOS_RECORDS = ("carries K5_HELPER_REC records: a macOS daemon names its helpers only in its __K2EMBED payload "
                 "(records are Linux-only)")
# K2_EMBED_SETS_END


def elf_machine(b, at=0):
    if b[at:at + 4] != b"\x7fELF" or len(b) < at + 64:
        return None
    if b[at + 4] != 2 or b[at + 5] != 1:  # ELFCLASS64, little-endian
        return None
    return struct.unpack_from("<H", b, at + 18)[0]


def embedded_elves(b, machine):
    """(offset, size, sha256) of each ELF64 of `machine` found after offset 0."""
    out = []
    i = 1
    while True:
        i = b.find(b"\x7fELF", i)
        if i < 0:
            return out
        if elf_machine(b, i) == machine:
            shoff = struct.unpack_from("<Q", b, i + 0x28)[0]
            shentsize, shnum = struct.unpack_from("<HH", b, i + 0x3A)
            size = shoff + shentsize * shnum
            if 4096 < size <= len(b) - i:
                out.append((i, size, hashlib.sha256(b[i:i + size]).hexdigest()))
        i += 1


def test_flag_problems(b):
    return ["carries %s (a test build) — refusing to sign" % flag.decode() for flag in TEST_FLAGS if flag in b]


def records(b):
    """([(v, name, sha256)], how many K5_HELPER_REC starts are not a record)."""
    recs, bad, i = [], 0, 0
    while True:
        i = b.find(b"K5_HELPER_REC ", i)
        if i < 0:
            return recs, bad
        m = RECORD.match(b, i)
        if m:
            recs.append(tuple(x.decode() for x in m.groups()))
        else:
            bad += 1
        i += 1


def marks(b):
    """[(offset, end, name or None)] for every K5HELPER: in b: end is just
    past a well-formed mark's NUL, or past "K5HELPER:" for any other, so a
    mark is a helper's own only when it ends inside that helper."""
    out, i = [], 0
    while True:
        i = b.find(b"K5HELPER:", i)
        if i < 0:
            return out
        m = MARK.match(b, i)
        out.append((i, m.end() if m else i + 9, m.group(1).decode() if m else None))
        i += 1


def version_key(v):
    """A sortable key for major.minor.patch with an optional pre-release
    (-rc.1) and build (+x) suffix, ordered as semver orders them: a
    pre-release below its release, numeric parts numerically, a shorter
    pre-release below a longer one it begins. None for anything else."""
    m = re.match(r"^(0|[1-9][0-9]{0,17})\.(0|[1-9][0-9]{0,17})\.(0|[1-9][0-9]{0,17})"
                 r"(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?\Z", v)
    if not m:
        return None
    pre = m.group(4)
    if pre is None:
        return (int(m.group(1)), int(m.group(2)), int(m.group(3)), 1)
    ids = []
    for p in pre.split("."):
        if p.isdigit():
            if len(p) > 18:
                return None
            ids.append((0, int(p), ""))
        else:
            ids.append((1, 0, p))
    return (int(m.group(1)), int(m.group(2)), int(m.group(3)), 0) + tuple(ids)


def older_than(version, first_recorded):
    """version < first_recorded. A version that doesn't parse counts as
    new (records required), and nothing is older than a placeholder."""
    v, f = version_key(version), version_key(first_recorded)
    return v is not None and f is not None and v < f


def helper_test_build(short, label, body):
    """Why the embedded helper short (ptyd, export, deskd, pane), read in
    its own bytes only, is a test build, or None: a stub-driver agent pane
    or a test-hostile k2-export. Never the whole daemon: k2-core, inside
    it, defines the pane's stub marker. (check-daemon-asset.py, k2sign.py
    and compute_release.py: word for word; crates/k2-signer the same.)"""
    for name, flag, what in HELPER_TEST_BUILDS:
        if name == short and flag in body:
            return "%s: the embedded program is %s (%s), refusing to sign" % (label, what, flag.decode())
    return None


def helper_problems(b, programs, expected, platform, version, first_recorded, legacy, required_from=None):
    """The helper checks every checker shares (crates/k2-signer's
    helper_problems, word for word). programs: (offset, size, sha256) of the
    embedded programs whose hash the daemon carries. required_from: the
    helpers with their own version line (default REQUIRED_FROM; () requires
    every helper). Returns (problems, [(name, offset, size, sha256)] of the
    recorded helpers found)."""
    if required_from is None:
        required_from = REQUIRED_FROM
    p, found = [], []
    recs, bad = records(b)
    if not recs and not bad and older_than(version, first_recorded):
        if not programs:
            p.append(legacy)
        return p, found
    if bad:
        p.append("%d K5_HELPER_REC record(s) not of the form K5_HELPER_REC v=1 name=<name> sha256=<64 hex>;" % bad)
    if not recs:
        p.append("carries no K5_HELPER_REC records: a daemon at v%s must name every embedded helper (%s)" % (version, ", ".join(expected)))
    named = []
    for v, name, sha in recs:
        if v != "1":
            p.append("a K5_HELPER_REC record for %s is format v%s, this checker reads v1" % (name, v))
        elif name not in expected:
            p.append("extra record: %s is not a helper the %s daemon embeds (%s)" % (name, platform, ", ".join(expected)))
        elif any(n == name for n, _ in named):
            p.append("extra record: two records name %s" % name)
        else:
            named.append((name, sha))
    if recs:
        for want in expected:
            not_yet = any(n == want and older_than(version, frm) for n, frm in required_from)
            if not not_yet and not any(n == want for n, _ in named):
                p.append("missing: no record for k2-%s" % want)
    allm = marks(b)
    ranges = []
    for name, sha in named:
        prog = next((x for x in programs if x[2] == sha), None)
        if prog is None:
            p.append("k2-%s: no embedded program has the recorded sha256 %s…" % (name, sha[:12]))
            continue
        at, size = prog[0], prog[1]
        ranges.append((at, at + size))
        why = helper_test_build(name, "k2-" + name, b[at:at + size])
        if why:
            p.append(why)
        inside = [n if e <= at + size else None for o, e, n in allm if at <= o < at + size]
        if len(inside) == 1 and inside[0] == name:
            found.append((name, at, size, sha))
        elif len(inside) == 1 and inside[0] is not None:
            p.append("k2-%s: the embedded program is marked k2-%s (swapped or mislabelled)" % (name, inside[0]))
        elif len(inside) == 1:
            p.append("k2-%s: the embedded program's name mark is not a K5HELPER v1 mark" % name)
        else:
            p.append("k2-%s: the embedded program carries %d name marks, not exactly one" % (name, len(inside)))
    for prog in programs:
        if not any(sha == prog[2] for _, _, sha in recs):
            p.append("an embedded program (sha256 %s…) whose hash the daemon carries has no record" % prog[2][:12])
    for o, _, _ in allm:
        if not any(s <= o < e for s, e in ranges):
            p.append("the daemon's own bytes hold a helper name mark at offset %d, outside every recorded helper" % o)
    return p, found


def linux_payload_problems(b):
    """A K2_EMBED payload inside a Linux daemon (the __K2EMBED scheme is
    macOS-only; a Linux daemon names its helpers in its records): a
    K2_EMBED_V1/K2_EMBED_V2 magic followed by its own version, flags 0, an
    entry count in range and a total length inside the file (the bare magic,
    as the k2-embed reader's own constant, is not one). k2daemon.rs's
    linux_payload_problems, word for word (check-daemon-asset.py and
    compute_release.py)."""
    p = []
    for ver in (1, 2):
        magic = b"K2_EMBED_V%d\0" % ver
        i = b.find(magic)
        while i >= 0:
            if i + 32 <= len(b):
                version, flags, count, total = struct.unpack_from("<IIIQ", b, i + 12)
                count_ok = count == 2 if ver == 1 else 1 <= count <= 16
                if version == ver and flags == 0 and count_ok and 32 <= total <= len(b) - i:
                    p.append("carries a K2_EMBED_V%d payload at offset %d: a Linux daemon names its helpers in "
                             "K5_HELPER_REC records only (__K2EMBED is macOS-only)" % (ver, i))
            i = b.find(magic, i + 1)
    return p


def k2embed_section(b):
    """(file offset, bytes) of the __K2EMBED,__payload section of a thin
    64-bit little-endian Mach-O (crates/k2-embed/src/macho.rs), or None when
    b is not such a Mach-O or has no __K2EMBED segment. A name is its bytes
    up to the first NUL, as macOS's getsectiondata (strncmp) and macho.rs
    read it. ValueError for a Mach-O whose load commands run past the file
    or do not fill their size exactly, a short LC_SEGMENT_64 or one whose
    size is not its sections', two __K2EMBED segments, or one that is not
    exactly one __payload section (no byte after either name's NUL), and
    for a zerofill section, one over the header and load commands, outside
    its segment or the file, or over another section, a __K2EMBED segment
    with more file bytes than it maps, and a section whose address is not
    its file offset's place in the segment (getsectiondata reads the
    address). (check-daemon-asset.py
    and k2sign.py: word for word.)"""
    if len(b) < 32 or b[:4] != b"\xcf\xfa\xed\xfe":
        return None
    ncmds, sizeofcmds = struct.unpack_from("<II", b, 16)
    off, end, found, others = 32, 32 + sizeofcmds, None, []
    if end > len(b) or ncmds > 4096:
        raise ValueError("its Mach-O load commands run past the file")
    def name16(at):
        raw = b[at:at + 16]
        name = raw.split(b"\0", 1)[0]
        return name, raw[len(name):].strip(b"\0") != b""
    def zerofill(flags):
        return flags & 0xFF in (0x1, 0xC, 0x12)  # S_ZEROFILL, S_GB_ZEROFILL, S_THREAD_LOCAL_ZEROFILL
    for _ in range(ncmds):
        if off + 8 > end:
            raise ValueError("its Mach-O load commands run past their size")
        cmd, size = struct.unpack_from("<II", b, off)
        if size < 8 or size % 8 or off + size > end:
            raise ValueError("a Mach-O load command at %d runs past the load commands or is not 8-byte aligned" % off)
        if cmd == 0x19:  # LC_SEGMENT_64
            if size < 72:
                raise ValueError("a short LC_SEGMENT_64 at %d (%d bytes)" % (off, size))
            segname, junk = name16(off + 8)
            vmaddr, vmsize, fileoff, filesize = struct.unpack_from("<QQQQ", b, off + 24)
            nsects = struct.unpack_from("<I", b, off + 64)[0]
            if size != 72 + 80 * nsects:
                raise ValueError("the LC_SEGMENT_64 at %d is not the size of its %d section(s)" % (off, nsects))
            if segname == b"__K2EMBED":
                if found is not None:
                    raise ValueError("two __K2EMBED segments")
                s = off + 72
                if junk or nsects != 1:
                    raise ValueError("its __K2EMBED segment is not exactly one __payload section")
                sect, sjunk = name16(s)
                sseg, ssjunk = name16(s + 16)
                if sect != b"__payload" or sseg != b"__K2EMBED" or sjunk or ssjunk:
                    raise ValueError("its __K2EMBED segment is not exactly one __payload section")
                saddr, ssize = struct.unpack_from("<QQ", b, s + 32)
                soff, flags = struct.unpack_from("<I", b, s + 48)[0], struct.unpack_from("<I", b, s + 64)[0]
                if zerofill(flags):
                    raise ValueError("its __K2EMBED,__payload section is zerofill (no bytes in the file)")
                if soff < end:
                    raise ValueError("its __K2EMBED,__payload section overlaps the Mach-O header and load commands")
                if soff + ssize > len(b):
                    raise ValueError("its __K2EMBED,__payload section runs past the file")
                if soff < fileoff or soff + ssize > fileoff + filesize:
                    raise ValueError("its __K2EMBED,__payload section lies outside its segment")
                # getsectiondata returns the section's address (plus the
                # slide), and the loader maps the segment's file bytes at its
                # vmaddr: the address must name the same bytes as the offset.
                if filesize > vmsize:
                    raise ValueError("its __K2EMBED segment has more file bytes than it maps")
                if saddr < vmaddr or saddr - vmaddr != soff - fileoff or saddr - vmaddr + ssize > vmsize:
                    raise ValueError("its __K2EMBED,__payload section's address is not its file offset's place in the segment")
                found = (soff, b[soff:soff + ssize])
            else:
                for k in range(nsects):
                    s = off + 72 + 80 * k
                    ssize = struct.unpack_from("<Q", b, s + 40)[0]
                    soff, flags = struct.unpack_from("<I", b, s + 48)[0], struct.unpack_from("<I", b, s + 64)[0]
                    if ssize and not zerofill(flags):
                        others.append((soff, soff + ssize))
        off += size
    if off != end:
        raise ValueError("its Mach-O load commands do not fill their size exactly")
    if found is not None and any(s < found[0] + len(found[1]) and found[0] < e for s, e in others):
        raise ValueError("its __K2EMBED,__payload section overlaps another section")
    return found


def k2embed_entries(data):
    """The helpers of a K2_EMBED_V1 or K2_EMBED_V2 payload, read as strictly
    as crates/k2-embed/src/format.rs decode_helpers reads it (header, every
    entry header, names, lengths, padding, no trailing bytes, V2's manifest
    digest, then every payload's sha256): (format version, [(name, offset in
    data, length, sha256 hex)]). ValueError for anything that reader
    refuses, an unknown K2_EMBED_V<n> first. (check-daemon-asset.py and
    k2sign.py: word for word.)"""
    magic = data[:12]
    if magic == b"K2_EMBED_V1\0":
        ver, hlen, elen = 1, 32, 80
    elif magic == b"K2_EMBED_V2\0":
        ver, hlen, elen = 2, 96, 112
    elif magic.startswith(b"K2_EMBED_V"):
        raise ValueError("unknown K2_EMBED format %r; this checker knows K2_EMBED_V1 and K2_EMBED_V2 only"
                         % magic.rstrip(b"\0").decode("ascii", "replace"))
    else:
        raise ValueError("not a K2_EMBED payload: header magic mismatch")
    label = "K2_EMBED_V%d" % ver
    if len(data) < hlen:
        raise ValueError("%s truncated at its header" % label)
    version, flags, count, total = struct.unpack_from("<IIIQ", data, 12)
    if version != ver:
        raise ValueError("unsupported K2_EMBED version field %d for the %s magic" % (version, label))
    if flags != 0:
        raise ValueError("%s flags must be 0, got %#x" % (label, flags))
    if (ver == 1 and count != 2) or (ver == 2 and not 1 <= count <= 16):
        raise ValueError("%s entry_count %d is out of range" % (label, count))
    if total != len(data) or total > 1 << 30:
        raise ValueError("%s total_len mismatch: header declares %d, section has %d" % (label, total, len(data)))
    if ver == 2:
        manifest = data[32:96]
        if not re.match(rb"^[0-9a-f]{64}\Z", manifest):
            raise ValueError("K2_EMBED_V2 manifest is not 64 lowercase hex characters")
        mh = hashlib.sha256(data[:32])
    pos, out = hlen, []
    for i in range(count):
        if pos + elen > len(data):
            raise ValueError("%s truncated at entry %d's header" % (label, i))
        word, reserved, plen = struct.unpack_from("<IIQ", data, pos)
        if ver == 1:
            name = {1: "k2-ptyd", 2: "k2-export"}.get(word)
            if name is None:
                raise ValueError("K2_EMBED_V1 entry %d has unknown kind %d" % (i, word))
            if any(n == name for n, _, _, _ in out):
                raise ValueError("K2_EMBED_V1 holds two %s entries" % name)
        else:
            field = data[pos + 80:pos + 112]
            name = field[:word].decode("ascii", "replace") if 1 <= word <= 32 else ""
            if not re.match(r"^[a-z][a-z0-9-]{0,31}\Z", name) or field[word:].strip(b"\0"):
                raise ValueError("K2_EMBED_V2 entry %d's name is not 1-32 of a-z, 0-9 and '-' (starting a-z)" % i)
            if out and out[-1][0] >= name:
                raise ValueError("K2_EMBED_V2 entry %d (%s) is a duplicate or out of order" % (i, name))
            mh.update(data[pos:pos + elen])
        if reserved:
            raise ValueError("%s entry %d reserved field must be 0" % (label, i))
        if plen < 4097:
            raise ValueError("%s %s payload is too small (%d bytes)" % (label, name, plen))
        sha = data[pos + 16:pos + 80]
        if not re.match(rb"^[0-9a-f]{64}\Z", sha):
            raise ValueError("%s %s sha256 is not 64 lowercase hex characters" % (label, name))
        start = pos + elen
        nxt = start + plen + (-plen % 16)
        if nxt > len(data):
            raise ValueError("%s truncated at %s's payload" % (label, name))
        if data[start + plen:nxt].strip(b"\0"):
            raise ValueError("%s entry %d has non-zero alignment padding" % (label, i))
        out.append((name, start, plen, sha.decode()))
        pos = nxt
    if pos != len(data):
        raise ValueError("%s has %d unexpected trailing bytes" % (label, len(data) - pos))
    if ver == 2 and mh.hexdigest().encode() != manifest:
        raise ValueError("K2_EMBED_V2 manifest SHA-256 mismatch (header or entry table changed)")
    for name, start, plen, sha in out:
        if hashlib.sha256(data[start:start + plen]).hexdigest() != sha:
            raise ValueError("%s %s SHA-256 mismatch" % (label, name))
    return ver, out


def payload_problems(b, version, first_recorded, required_from, recs, allm):
    """The standalone macOS daemon's helpers by its __K2EMBED payload (the
    macho mode packs them after the build; records are Linux-only, so any
    record beside the payload is refused): None when b has no __K2EMBED
    segment (mac_daemon_helpers then refuses it from first_recorded on),
    else (problems, [(helper, offset, size, sha256)] found, [(payload name,
    offset, size, sha256)] of every entry). recs: (records, malformed
    count); allm: the name marks. The set is pinned per version:
    K2_EMBED_V1 (no pane) only below the pane's line (required_from; ()
    requires it), K2_EMBED_V2 exactly EMBED_SET_V2. Each entry must carry
    exactly one name mark, its own, except on a daemon older than
    first_recorded (an already-trusted release whose helpers carried none),
    and the daemon's own bytes none. (check-daemon-asset.py and k2sign.py:
    word for word.)"""
    try:
        sec = k2embed_section(b)
        if sec is None:
            return None
        at, data = sec
        ver, entries = k2embed_entries(data)
    except ValueError as e:
        return ["its __K2EMBED payload: %s" % e], [], []
    p, found, short = [], [], dict(EMBED_NAMES)
    if recs[0] or recs[1]:
        p.append(MACOS_RECORDS)
    names = tuple(sorted(n for n, _, _, _ in entries))
    no_pane_yet = any(n == "pane" and older_than(version, frm) for n, frm in required_from)
    if ver == 1 and not no_pane_yet:
        p.append("missing: its K2_EMBED_V1 payload has no k5-agent; a daemon at v%s embeds %s (K2_EMBED_V2)"
                 % (version, ", ".join(EMBED_SET_V2)))
    elif ver == 2 and names != EMBED_SET_V2:
        p.append("its K2_EMBED_V2 payload names %s; the macOS daemon's K2_EMBED_V2 set is exactly %s"
                 % (", ".join(names), ", ".join(EMBED_SET_V2)))
    legacy = older_than(version, first_recorded)
    placed = [(name, at + off, size, sha) for name, off, size, sha in entries]
    for name, start, size, sha in placed:
        if name not in short:
            continue
        why = helper_test_build(short[name], name, b[start:start + size])
        if why:
            p.append(why)
        inside = [n if e <= start + size else None for o, e, n in allm if start <= o < start + size]
        if inside == [short[name]] or (legacy and not inside):
            found.append((short[name], start, size, sha))
        elif len(inside) == 1 and inside[0] is not None:
            p.append("%s: the embedded program is marked k2-%s (swapped or mislabelled)" % (name, inside[0]))
        elif len(inside) == 1:
            p.append("%s: the embedded program's name mark is not a K5HELPER v1 mark" % name)
        else:
            p.append("%s: the embedded program carries %d name marks, not exactly one" % (name, len(inside)))
    for o, _, _ in allm:
        if not any(s <= o < s + z for _, s, z, _ in placed):
            p.append("the daemon's own bytes hold a helper name mark at offset %d, outside every embedded helper" % o)
    return p, found, placed


def check(path, arch, version, first_recorded=None, required_from=None):
    problems = []
    if arch not in MACHINES:
        return ["unknown arch %r" % arch], None
    if first_recorded is None:
        first_recorded = FIRST_RECORDED_VERSION
    with open(path, "rb") as f:
        b = f.read()
    m = elf_machine(b)
    if m is None:
        problems.append("not an ELF64 little-endian file")
    elif m != MACHINES[arch]:
        problems.append("ELF machine %d, expected %d (%s)" % (m, MACHINES[arch], arch))
    markers = MARKER.findall(b)
    if len(markers) != 1:
        problems.append("expected exactly one K2_DAEMON_BUILD marker, found %d" % len(markers))
    else:
        v, os_, a = (x.decode() for x in markers[0])
        if v != version:
            problems.append("built as v%s, release is v%s" % (v, version))
        if os_ != "linux" or a != arch:
            problems.append("marker says os=%s arch=%s, expected linux %s" % (os_, a, arch))
    problems.extend(test_flag_problems(b))
    programs = [e for e in embedded_elves(b, MACHINES[arch]) if e[2].encode() in b]
    hp, found = helper_problems(b, programs, HELPERS_LINUX, "linux", version, first_recorded,
                                "does not embed k2-ptyd (no embedded %s ELF whose sha256 the daemon carries; P84)" % arch,
                                required_from)
    problems += hp
    problems += linux_payload_problems(b)
    summary = (", ".join("k2-%s %s…" % (n, sha[:12]) for n, _, _, sha in found) + " named and hashed") if found \
        else ("k2-ptyd %s… embedded (no records: older than v%s)" % (programs[0][2][:12], first_recorded) if programs else "")
    return problems, summary


def check_macos_payload(path, version, first_recorded=None, required_from=None):
    """(problems, summary) for a standalone macOS daemon's __K2EMBED
    payload (--macos-payload)."""
    if first_recorded is None:
        first_recorded = FIRST_RECORDED_VERSION
    if required_from is None:
        required_from = REQUIRED_FROM
    with open(path, "rb") as f:
        b = f.read()
    pp = payload_problems(b, version, first_recorded, required_from, records(b), marks(b))
    if pp is None:
        return ["carries no __K2EMBED payload (not a thin 64-bit Mach-O with a __K2EMBED segment)"], ""
    problems, found, placed = pp
    problems = test_flag_problems(b) + problems
    names = dict((n, x) for x, n in EMBED_NAMES)
    return problems, ", ".join("%s %s…" % (names[n], sha[:12]) for n, _, _, sha in found) + " named, hashed and pinned"


def main(argv):
    if len(argv) == 3 and argv[1] == "--test-flags":
        path = argv[2]
        with open(path, "rb") as f:
            problems = test_flag_problems(f.read())
        for p in problems:
            print("%s: %s" % (path, p))
        if problems:
            sys.exit(1)
        print("%s: ok (no test flag)" % path)
        return
    args = argv[1:]
    macos = args[:1] == ["--macos-payload"]
    if macos:
        args = args[1:]
    first, req = None, None
    if args[:1] == ["--require-records"]:
        # Nothing is older than the placeholder ("0.0.0" would let a
        # 0.0.0-rc.N pass on its hash).
        args, first, req = args[1:], "SET-AT-LANDING", ()
    if macos:
        if len(args) != 2:
            sys.exit(__doc__)
        path, version = args
        problems, summary = check_macos_payload(path, version, first, req)
        if problems:
            for p in problems:
                print("%s: %s" % (path, p))
            sys.exit(1)
        print("%s: ok (__K2EMBED v%s, %s)" % (path, version, summary))
        return
    if len(args) != 3:
        sys.exit(__doc__)
    path, arch, version = args
    problems, summary = check(path, arch, version, first, req)
    if problems:
        for p in problems:
            print("%s: %s" % (path, p))
        sys.exit(1)
    print("%s: ok (ELF %s, marker v%s, %s)" % (path, arch, version, summary))


if __name__ == "__main__":
    main(sys.argv)
