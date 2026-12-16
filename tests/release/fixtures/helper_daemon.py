"""Fake embedded helpers for the release tests (never on the signing path).

A K2 daemon embeds its helpers the way crates/k2-daemon/build.rs does: each
helper's bytes (which carry exactly one `K5HELPER:v1:<name>` NUL-ended mark,
the helper's main.rs) and one record per helper, `K5_HELPER_REC v=1 name=<name>
sha256=<hex>;`. The test scripts' inline builders import this file:

    sys.dont_write_bytecode = True
    sys.path.insert(0, os.environ["K2_HELPER_FIXTURES"]); import helper_daemon
    blob, shas = helper_daemon.embedded(machine, flags)

or run it:

    helper_daemon.py helper <out> <x86_64|aarch64> <name> [two-marks|no-mark]
    helper_daemon.py daemon <out> <x86_64|aarch64> <version> [flags...]
    helper_daemon.py macho <out> <name> [two-marks|no-mark|marked=<other>]
    helper_daemon.py append <daemon> [bad-hash=<name>] <name>=<file>...
    helper_daemon.py macho-daemon <out> [<text>]
    helper_daemon.py pack <base> <out> [v2] <name>=<file>...
    helper_daemon.py pack-has <daemon> <name>=<file>...
    helper_daemon.py seam <k2sign.py or check-daemon-asset.py> <out>

macho: a macOS helper shaped like a signed one (an arm64 MH_EXECUTE whose
LC_CODE_SIGNATURE ends the file, so k2sign.py's finder reads its length),
carrying its name mark, for the packaging tests' nested K2 Daemon.app
helpers. append: what crates/k2-daemon/build.rs adds to a daemon that
embeds those files, for the tests' stub cargo: each file's bytes, then one
record per file (bad-hash=<name>: that record names other bytes).

macho-daemon: a base daemon shaped like a linked arm64 one (an MH_EXECUTE
with no __K2EMBED segment), holding <text>. pack: what k2-embed-pack
writes, for the packaging tests' stub packer: the helpers' __K2EMBED
payload (payload(): K2_EMBED_V1 for exactly {k2-ptyd, k2-export}, else
K2_EMBED_V2, as crates/k2-embed/src/format.rs encode_helpers; v2 forces
V2) in an LC_SEGMENT_64 __K2EMBED,__payload section of a thin arm64 Mach-O
that also holds the base's bytes, when the base is a Mach-O; after a shell
base's own lines (`# __K2EMBED`, never run), so it still runs as a script,
otherwise. pack-has: the daemon holds the payload of exactly those files
(the stub packer's verify). seam: a copy of that checker for a stub
project, with stub_section.py's section reader before its main guard.

flags (embedded and daemon): legacy (the shape before records: k2-ptyd and
its sha256 only), no-ptyd (nothing embedded), drop-<name>, swap (ptyd's and
export's records exchanged), extra (an unknown recorded helper), dup (a
second record for ptyd), mismatch (ptyd's bytes marked export), two-marks
(ptyd carries two marks), wrong-hash (deskd's record names other bytes),
outside-mark (a mark in the daemon's own bytes), stray (a carried-hash
program with no record), macos (ptyd, export and the pane); daemon also takes
no-marker, two-markers, testkeys.
"""

import hashlib
import os
import struct
import sys

LINUX = ("ptyd", "export", "deskd", "pane")
MACOS = ("ptyd", "export", "pane")
MACHINES = {"x86_64": 62, "aarch64": 183}


def helper(machine, name, marks=None, size=8192):
    """A linked-ELF-shaped helper of `size` bytes (its section headers end
    the file) carrying `marks` (default: its own name once)."""
    h = bytearray(64)
    h[0:4] = b"\x7fELF"
    h[4] = 2
    h[5] = 1
    h[6] = 1
    struct.pack_into("<H", h, 18, machine)
    struct.pack_into("<Q", h, 0x28, size - 2 * 64)
    struct.pack_into("<HH", h, 0x3A, 64, 2)
    # The same bytes for the same helper every time (a dual build's two
    # daemons must match), different for each name and arch.
    seed, fill = b"%d:%s:%d" % (machine, name.encode(), size), b""
    while len(fill) < size - 64:
        seed = hashlib.sha256(seed).digest()
        fill += seed
    body = bytearray(fill[:size - 64])
    for i, m in enumerate([name] if marks is None else marks):
        t = b"K5HELPER:v1:" + m.encode() + b"\0"
        body[192 + 64 * i:192 + 64 * i + len(t)] = t
    return bytes(h) + bytes(body)


MH_MAGIC_64 = b"\xcf\xfa\xed\xfe"
CPU_ARM64 = 0x0100000C


def macho(name, marks=None, size=8192):
    """An arm64 MH_EXECUTE of `size` bytes whose one load command is an
    LC_CODE_SIGNATURE ending at `size` (where codesign puts it), carrying
    `marks` (default: its own name once), the same bytes for the same name."""
    h = MH_MAGIC_64 + struct.pack("<IIIIIII", CPU_ARM64, 0, 2, 1, 16, 0, 0)
    h += struct.pack("<IIII", 0x1D, 16, size - 64, 64)
    seed, fill = b"macho:%s:%d" % (name.encode(), size), b""
    while len(fill) < size - len(h):
        seed = hashlib.sha256(seed).digest()
        fill += seed
    body = bytearray(fill[:size - len(h)])
    for i, m in enumerate([name] if marks is None else marks):
        t = b"K5HELPER:v1:" + m.encode() + b"\0"
        body[128 + 64 * i:128 + 64 * i + len(t)] = t
    return bytes(h) + bytes(body)


def append(daemon_path, parts, bad_hash=None):
    """Append to `daemon_path` what build.rs embeds for `parts`
    [(name, file)]: each file's bytes, then a record per file."""
    blobs = [(n, open(f, "rb").read()) for n, f in parts]
    recs = b""
    for n, b in blobs:
        s = sha(b)
        if n == bad_hash:
            s = "0" * 12 + s[12:]
        recs += b"K5_HELPER_REC v=1 name=%s sha256=%s;" % (n.encode(), s.encode())
    with open(daemon_path, "ab") as o:
        o.write(b"".join(b for _, b in blobs) + recs)


def sha(b):
    return hashlib.sha256(b).hexdigest()


def embedded(machine, flags=()):
    """(bytes to append after a daemon's own code, {name: sha256 of each
    embedded helper}) for these flags."""
    flags = set(flags)
    if "no-ptyd" in flags:
        return b"", {}
    names = MACOS if "macos" in flags else LINUX
    if "legacy" in flags:
        p = helper(machine, "ptyd")
        return p + sha(p).encode(), {"ptyd": sha(p)}
    parts = []
    for n in names:
        if "drop-" + n in flags:
            continue
        marks = None
        if n == "ptyd" and "mismatch" in flags:
            marks = ["export"]
        if n == "ptyd" and "two-marks" in flags:
            marks = ["ptyd", "export"]
        h = helper(machine, n, marks)
        test_build = {"pane": b"PANE_STUB_DRIVER_TEST_BUILD_7f3a91", "export": b"K2_EXPORT_TEST_HOSTILE_ENABLED"}.get(n)
        if test_build and ("stub-pane" if n == "pane" else "hostile-export") in flags:
            h = h[:1024] + test_build + h[1024 + len(test_build):]
        parts.append((n, h))
    if "extra" in flags:
        parts.append(("spare", helper(machine, "spare")))
    recs = [(n, sha(b)) for n, b in parts]
    if "swap" in flags:
        d = dict(recs)
        recs = [(n, d["export"] if n == "ptyd" else d["ptyd"] if n == "export" else s) for n, s in recs]
    if "wrong-hash" in flags:
        recs = [(n, "0" * 4 + s[4:] if n == "deskd" else s) for n, s in recs]
    if "dup" in flags:
        recs.append(("ptyd", dict(recs)["ptyd"]))
    out = b"".join(b for _, b in parts)
    out += b"".join(b"K5_HELPER_REC v=1 name=%s sha256=%s;" % (n.encode(), s.encode()) for n, s in recs)
    if "outside-mark" in flags:
        out += b"\0K5HELPER:v1:ptyd\0"
    if "stub-own" in flags:
        # k2-core in the daemon itself defines the pane's stub marker.
        out += b"\0PANE_STUB_DRIVER_TEST_BUILD_7f3a91\0K2_EXPORT_TEST_HOSTILE_ENABLED\0"
    if "stray" in flags:
        s = helper(machine, "stray")
        out += s + sha(s).encode()
    return out, {n: sha(b) for n, b in parts}


def _v1(ptyd, export):
    out = b"K2_EMBED_V1\0" + struct.pack("<IIIQ", 1, 0, 2, 0)
    for kind, p in ((1, ptyd), (2, export)):
        out += struct.pack("<IIQ", kind, 0, len(p)) + sha(p).encode() + p + b"\0" * (-len(p) % 16)
    return out[:24] + struct.pack("<Q", len(out)) + out[32:]


def payload(parts, v2=False):
    """[(name, bytes)] as the packer embeds them: K2_EMBED_V1 for exactly
    {k2-ptyd, k2-export} (unless v2), else K2_EMBED_V2, its entries sorted
    by name and its manifest over the header and entry headers."""
    d = dict(parts)
    if not v2 and sorted(d) == ["k2-export", "k2-ptyd"]:
        return _v1(d["k2-ptyd"], d["k2-export"])
    ents = sorted(parts)
    total = 96 + sum(112 + len(p) + (-len(p) % 16) for _, p in ents)
    head = b"K2_EMBED_V2\0" + struct.pack("<IIIQ", 2, 0, len(ents), total)
    body, man = b"", hashlib.sha256(head)
    for n, p in ents:
        eh = struct.pack("<IIQ", len(n), 0, len(p)) + sha(p).encode() + n.encode().ljust(32, b"\0")
        man.update(eh)
        body += eh + p + b"\0" * (-len(p) % 16)
    return head + man.hexdigest().encode() + body


def macho_daemon(text=b"base-daemon"):
    """A linked-daemon-shaped arm64 MH_EXECUTE with no __K2EMBED (no
    signature either, so no finder counts it as a helper)."""
    h = MH_MAGIC_64 + struct.pack("<IIIIIII", CPU_ARM64, 0, 2, 0, 0, 0, 0)
    return h + b"\0" * 32 + text + b"\0" * 4096


def packed(base, blob):
    """base with the payload blob: a thin Mach-O of the base's CPU and
    subtype whose one load command is LC_SEGMENT_64 __K2EMBED with one
    __payload section (a Mach-O base), or base's own lines with the payload
    after them (a shell base)."""
    if base[:4] != MH_MAGIC_64:
        return base + b"\n# __K2EMBED\n" + blob
    data = base + b"\0" * (-len(base) % 16)
    off = 32 + 152 + len(data)
    off += -off % 16
    seg = struct.pack("<II16sQQQQIIII", 0x19, 152, b"__K2EMBED", 0, len(blob), off, len(blob), 1, 1, 1, 0)
    sec = struct.pack("<16s16sQQIIIIIIII", b"__payload", b"__K2EMBED", 0, len(blob), off, 4, 0, 0, 0, 0, 0, 0)
    out = MH_MAGIC_64 + base[4:12] + struct.pack("<IIIII", 2, 1, 152, 0, 0) + seg + sec + data
    return out + b"\0" * (off - len(out)) + blob


def daemon(arch, version, flags=()):
    flags = set(flags)
    machine = MACHINES[arch]
    body = helper(machine, "outer", marks=[], size=4096)
    body += embedded(machine, flags)[0]
    marker = b"K2_DAEMON_BUILD v=%s os=linux arch=%s;" % (version.encode(), arch.encode())
    if "no-marker" not in flags:
        body += b"\0" + marker
    if "two-markers" in flags:
        body += b"\0" + marker
    if "testkeys" in flags:
        body += b"\0K2_SEW_TEST_PINS_ENABLED"
    return body


def main(argv):
    if len(argv) >= 5 and argv[1] == "helper":
        out, arch, name = argv[2:5]
        rest = argv[5:]
        marks = [name, name] if "two-marks" in rest else [] if "no-mark" in rest else None
        open(out, "wb").write(helper(MACHINES[arch], name, marks))
        return 0
    if len(argv) >= 5 and argv[1] == "daemon":
        out, arch, version = argv[2:5]
        open(out, "wb").write(daemon(arch, version, argv[5:]))
        return 0
    if len(argv) >= 4 and argv[1] == "macho":
        out, name = argv[2:4]
        rest = argv[4:]
        other = [r.split("=", 1)[1] for r in rest if r.startswith("marked=")]
        marks = [name, name] if "two-marks" in rest else [] if "no-mark" in rest else other or None
        open(out, "wb").write(macho(name, marks))
        return 0
    if len(argv) >= 3 and argv[1] == "append":
        bad = [a.split("=", 1)[1] for a in argv[3:] if a.startswith("bad-hash=")]
        parts = [tuple(a.split("=", 1)) for a in argv[3:] if not a.startswith("bad-hash=")]
        if not parts or any(len(x) != 2 or not x[1] for x in parts):
            sys.stderr.write("helper_daemon.py append: give <name>=<file> for each embedded helper\n")
            return 2
        append(argv[2], parts, bad[0] if bad else None)
        return 0
    if len(argv) == 4 and argv[1] == "seam":
        src, guard = open(argv[2]).read(), '\nif __name__ == "__main__":\n'
        seam = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "stub_section.py")).read()
        if src.count(guard) != 1 or src.count("\ndef k2embed_section(b):\n") != 1:
            sys.stderr.write("helper_daemon.py seam: %s has no one main guard and k2embed_section\n" % argv[2])
            return 2
        open(argv[3], "w").write(src.replace(guard, seam + "\n" + guard))
        return 0
    if len(argv) >= 3 and argv[1] == "macho-daemon":
        open(argv[2], "wb").write(macho_daemon(argv[3].encode() if len(argv) > 3 else b"base-daemon"))
        return 0
    if len(argv) >= 4 and argv[1] in ("pack", "pack-has"):
        rest = argv[4:] if argv[1] == "pack" else argv[3:]
        v2 = "v2" in rest
        parts = [tuple(a.split("=", 1)) for a in rest if a != "v2"]
        if not parts or any(len(x) != 2 or not x[1] for x in parts):
            sys.stderr.write("helper_daemon.py %s: give <name>=<file> for each helper\n" % argv[1])
            return 2
        blob = payload([(n, open(f, "rb").read()) for n, f in parts], v2)
        if argv[1] == "pack-has":
            return 0 if blob in open(argv[2], "rb").read() else 1
        open(argv[3], "wb").write(packed(open(argv[2], "rb").read(), blob))
        return 0
    sys.stderr.write(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))
