#!/usr/bin/env python3
"""Byte checks on a Linux k2-daemon release asset before z3mbpZ signs it.

Usage: check-daemon-asset.py [--require-records] <file> <arch> <version>
       check-daemon-asset.py --test-flags <file>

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
MARKER = re.compile(rb"K2_DAEMON_BUILD v=([0-9.]+(?:-rc\.[0-9]+)?) os=([a-z]+) arch=([a-z0-9_]+);")
# K2_HELPERS_BEGIN: the helpers each daemon embeds, per platform. Inline in
# each of the five checkers (k2daemon.rs, this file, compute_release.py,
# linux-ptyd-embed.sh, k2sign.py), which are pinned one by one and run
# isolated; tests/release/embedded-helpers.sh fails when they differ.
HELPERS_LINUX = ("ptyd", "export", "deskd", "pane")
HELPERS_MACOS = ("ptyd", "export", "pane")
HELPERS_MACOS_APP = ()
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
                 r"(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$", v)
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
    summary = (", ".join("k2-%s %s…" % (n, sha[:12]) for n, _, _, sha in found) + " named and hashed") if found \
        else ("k2-ptyd %s… embedded (no records: older than v%s)" % (programs[0][2][:12], first_recorded) if programs else "")
    return problems, summary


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
    first, req = None, None
    if args[:1] == ["--require-records"]:
        # Nothing is older than the placeholder ("0.0.0" would let a
        # 0.0.0-rc.N pass on its hash).
        args, first, req = args[1:], "SET-AT-LANDING", ()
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
