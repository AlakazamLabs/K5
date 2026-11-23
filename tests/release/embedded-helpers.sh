#!/usr/bin/env bash
# embedded-helpers.sh — every embedded helper named and hashed, checked the
# same way by all five checkers (crates/k2-signer/src/k2daemon.rs,
# scripts/lib/check-daemon-asset.py, scripts/ci/compute_release.py,
# scripts/linux-ptyd-embed.sh, scripts/k2sign/k2sign.py), on fake daemons
# from tests/release/fixtures/helper_daemon.py. Runs on Linux and macOS
# (no codesign: k2sign's macOS signature check is stubbed here and run for
# real by tests/release/k2sign-s3.sh on a Mac). No skips.
#
#   bash tests/release/embedded-helpers.sh
# K2_SIGNER_CHECK=<built k2daemon_check example> saves a cargo run.
set -euo pipefail
export PYTHONDONTWRITEBYTECODE=1
REPO="$(cd "$(dirname "$0")/../.." && pwd)"
FIX="$REPO/tests/release/fixtures"
export K2_HELPER_FIXTURES="$FIX" REPO
tmp="$(mktemp -d)"
export TMPD="$tmp"
trap 'rm -rf "$tmp"' EXIT
npass=0 nfail=0
pass() { echo "  ok: $1"; npass=$((npass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || printf '%s\n' "$2" | sed 's/^/        /' >&2; nfail=$((nfail + 1)); }
if [ -z "${K2_SIGNER_CHECK:-}" ]; then
    (cd "$REPO" && cargo build --locked -q -p k2-signer --example k2daemon_check) || { echo "FAIL: could not build k2-signer's k2daemon_check" >&2; exit 1; }
    K2_SIGNER_CHECK="${CARGO_TARGET_DIR:-$REPO/target}/debug/examples/k2daemon_check"
fi
[ -x "$K2_SIGNER_CHECK" ] || { echo "FAIL: no k2daemon_check at $K2_SIGNER_CHECK" >&2; exit 1; }
export K2_SIGNER_CHECK

echo "== the five helper lists and the version line are the same everywhere =="
if out="$(python3 -I - <<'PY' 2>&1
import os, re
repo = os.environ["REPO"]
files = ["crates/k2-signer/src/k2daemon.rs", "scripts/lib/check-daemon-asset.py", "scripts/ci/compute_release.py",
         "scripts/linux-ptyd-embed.sh", "scripts/k2sign/k2sign.py"]
lists = {}
for f in files:
    s = open(os.path.join(repo, f)).read()
    assert s.count("K2_HELPERS_BEGIN") == 1 and s.count("K2_HELPERS_END") == 1, "%s: one K2_HELPERS block" % f
    block = s[s.index("K2_HELPERS_BEGIN"):s.index("K2_HELPERS_END")]
    got = {}
    for line in block.splitlines():
        m = re.search(r"HELPERS_(LINUX|MACOS_APP|MACOS)\b[^=]*=(.*)$", line)
        if m:
            assert m.group(1) not in got, "%s: HELPERS_%s twice" % (f, m.group(1))
            got[m.group(1)] = re.findall(r'"([a-z0-9-]+)"', m.group(2))
    assert sorted(got) == ["LINUX", "MACOS", "MACOS_APP"], "%s: lists %s" % (f, sorted(got))
    lists[f] = got
first = lists[files[0]]
for f, got in lists.items():
    assert got == first, "%s says %s, %s says %s" % (f, got, files[0], first)
assert first["LINUX"] == ["ptyd", "export", "deskd"] and first["MACOS"] == ["ptyd", "export"] and first["MACOS_APP"] == [], first
frv = {}
for f in ("crates/k2-signer/src/k2daemon.rs", "scripts/lib/check-daemon-asset.py", "scripts/k2sign/k2sign.py"):
    m = re.findall(r'^(?:pub const )?FIRST_RECORDED_VERSION(?:: &str)? = "([^"]*)"', open(os.path.join(repo, f)).read(), re.M)
    assert len(m) == 1, "%s: one FIRST_RECORDED_VERSION, found %s" % (f, m)
    frv[f] = m[0]
assert len(set(frv.values())) == 1, "FIRST_RECORDED_VERSION differs: %s" % frv
v = list(frv.values())[0]
# A version, or a pre-release one (0.47.7-0: the release candidates of
# the landing release are checked too), or the placeholder.
VER = r"^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?$"
assert v == "SET-AT-LANDING" or re.match(VER, v), "FIRST_RECORDED_VERSION is neither the placeholder nor a version: %r" % v
# Each macOS helper signs as <app id>.<name> by helper_id.
ks_src = open(os.path.join(repo, "scripts/k2sign/k2sign.py")).read()
hid = ks_src[ks_src.index("\ndef helper_id(app_id, name):"):]
assert hid.split("\ndef ")[1].rstrip().endswith('return "%s.%s" % (app_id, name)'), "k2sign.py helper_id must be <app id>.<name>"
print("lists %s; FIRST_RECORDED_VERSION %s in all three" % (first, v))
PY
)"; then pass "the five checkers' inline lists are identical per platform, and the version line is one value: $out"; else fail "list identity" "$out"; fi
frv="$(sed -n 's/^FIRST_RECORDED_VERSION = "\(.*\)"$/\1/p' "$REPO/scripts/lib/check-daemon-asset.py")"
guard="$(grep -o "grep -q '[^']*'" "$REPO/scripts/k2sign/install.sh" | head -1 | sed "s/^grep -q '//; s/'\$//")"
if [ -n "$guard" ] && { [ "$frv" != SET-AT-LANDING ] || { grep -q "$guard" "$REPO/scripts/lib/check-daemon-asset.py" && grep -q "$guard" "$REPO/scripts/k2sign/k2sign.py"; }; }; then
    pass "install.sh's placeholder guard ('$guard') matches the placeholder line in both pinned Python checkers"
else
    fail "install.sh placeholder guard" "guard=$guard frv=$frv"
fi

echo "== check-daemon-asset.py, compute_release.py, k2sign.py and k2-signer: one verdict per daemon =="
if out="$(python3 -I - <<'PY' 2>&1
import importlib.util, os, subprocess, sys
sys.dont_write_bytecode = True
sys.path.insert(0, os.environ["K2_HELPER_FIXTURES"])
import helper_daemon as hd
repo, tmp = os.environ["REPO"], os.environ["TMPD"]
def load(name, path):
    spec = importlib.util.spec_from_file_location(name, os.path.join(repo, path))
    m = importlib.util.module_from_spec(spec); spec.loader.exec_module(m); return m
cda = load("cda", "scripts/lib/check-daemon-asset.py")
cr = load("cr", "scripts/ci/compute_release.py")
ks = load("k2sign", "scripts/k2sign/k2sign.py")
npass = nfail = 0
def ok(c, what, detail=""):
    global npass, nfail
    if c:
        npass += 1; print("  ok: " + what)
    else:
        nfail += 1; print("  FAIL: " + what + ("\n        " + str(detail) if detail else ""))
def write(name, b):
    p = os.path.join(tmp, name); open(p, "wb").write(b); return p
def cli(path, arch, version, *extra):
    r = subprocess.run([sys.executable, "-I", os.path.join(repo, "scripts/lib/check-daemon-asset.py")] + list(extra) + [path, arch, version],
                       stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    return r.returncode, r.stdout.decode()
def rust(path, arch, version):
    r = subprocess.run([os.environ["K2_SIGNER_CHECK"], path, arch, version], stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    lines = r.stdout.decode().splitlines()
    return r.returncode, ([] if lines == ["ok"] else lines)
V = "9.9.9"
LEGACY = "does not embed k2-ptyd (no embedded %s ELF whose sha256 the daemon carries; P84)"
cases = [
    ([], None),
    (["swap"], "k2-ptyd: the embedded program is marked k2-export (swapped or mislabelled)"),
    (["drop-deskd"], "missing: no record for k2-deskd"),
    (["macos"], "missing: no record for k2-deskd"),
    (["extra"], "extra record: pane is not a helper the linux daemon embeds (ptyd, export, deskd)"),
    (["dup"], "extra record: two records name ptyd"),
    (["mismatch"], "k2-ptyd: the embedded program is marked k2-export (swapped or mislabelled)"),
    (["two-marks"], "k2-ptyd: the embedded program carries 2 name marks, not exactly one"),
    (["wrong-hash"], "k2-deskd: no embedded program has the recorded sha256 0000"),
    (["outside-mark"], "the daemon's own bytes hold a helper name mark at offset"),
    (["stray"], "whose hash the daemon carries has no record"),
    (["legacy"], "carries no K5_HELPER_REC records: a daemon at v9.9.9 must name every embedded helper (ptyd, export, deskd)"),
    (["no-ptyd"], "carries no K5_HELPER_REC records"),
]
for arch in ("x86_64", "aarch64"):
    mach = hd.MACHINES[arch]
    for flags, want in cases:
        name = "-".join(flags) or "good"
        path = write("d-%s-%s" % (arch, name), hd.daemon(arch, V, flags))
        rc, out = cli(path, arch, V)
        label = "%s %s" % (arch, name)
        if want is None:
            ok(rc == 0 and "named and hashed" in out, "check-daemon-asset.py passes a good %s daemon: %s" % (arch, out.strip().split(": ", 1)[-1]), out)
        else:
            ok(rc == 1 and want in out, "check-daemon-asset.py refuses %s: %s" % (label, want), out)
        b = open(path, "rb").read()
        py, _ = cda.check(path, arch, V)
        progs = [e for e in cda.embedded_elves(b, mach) if e[2].encode() in b]
        k2s, _ = ks.helper_problems(b, progs, ks.HELPERS_LINUX, "linux", V, ks.FIRST_RECORDED_VERSION, LEGACY % arch)
        crp = cr.helper_problems(b, cr.elf_programs(b, mach), cr.HELPERS_LINUX, "linux")
        rrc, rp = rust(path, arch, V)
        same = lambda xs: [x for x in xs if not x.startswith("carries no K5_HELPER_REC records")]
        ok(py == k2s == rp and same(py) == same(crp) and (rrc == 0) == (not py),
           "%s: k2-signer, check-daemon-asset.py, k2sign.py and compute_release.py agree (%d problem(s))" % (label, len(py)),
           "cda=%s\n        k2sign=%s\n        rust(rc %d)=%s\n        compute_release=%s" % (py, k2s, rrc, rp, crp))
# The version line (three checkers carry it; compute_release.py always wants records).
p = write("legacy-0.47.0", hd.daemon("x86_64", "0.47.0", ["legacy"]))
ok(cda.check(p, "x86_64", "0.47.0", "0.47.1")[0] == [], "below FIRST_RECORDED_VERSION, no records: accepted on its hash (check-daemon-asset.py)")
b = open(p, "rb").read()
progs = [e for e in cda.embedded_elves(b, 62) if e[2].encode() in b]
ok(ks.helper_problems(b, progs, ks.HELPERS_LINUX, "linux", "0.47.0", "0.47.1", "x")[0] == [], "and in k2sign.py's copy of the rules")
p1 = write("legacy-0.47.1", hd.daemon("x86_64", "0.47.1", ["legacy"]))
pr = cda.check(p1, "x86_64", "0.47.1", "0.47.1")[0]
ok(any("carries no K5_HELPER_REC records: a daemon at v0.47.1" in x for x in pr), "at FIRST_RECORDED_VERSION, no records: refused", pr)
pr = cda.check(write("drop-0.47.1", hd.daemon("x86_64", "0.47.1", ["drop-export"])), "x86_64", "0.47.1", "0.47.1")[0]
ok(pr == ["missing: no record for k2-export"], "at it, an incomplete set: refused", pr)
pr = cda.check(write("none-0.47.0", hd.daemon("x86_64", "0.47.0", ["no-ptyd"])), "x86_64", "0.47.0", "0.47.1")[0]
ok(pr == [LEGACY % "x86_64"], "below it with nothing embedded: the plain words", pr)
rc, out = cli(p, "x86_64", "0.47.0", "--require-records")
ok(rc == 1 and "carries no K5_HELPER_REC records" in out, "--require-records refuses an old-shaped daemon whatever the constant says", out)
ok(cda.FIRST_RECORDED_VERSION != "SET-AT-LANDING" or cli(p, "x86_64", "0.47.0")[0] == 1, "the placeholder reads as: every daemon must name its helpers")
# The version order (the same table as the_version_line in k2daemon.rs): a
# pre-release below its release; a version that does not parse is new.
table = [("0.47.0-rc.1", "0.47.0", True), ("0.47.0", "0.47.0-rc.1", False), ("0.46.9-rc.2", "0.47.0", True),
         ("0.47.1-rc.1", "0.47.0", False), ("0.47.0-alpha", "0.47.0-beta", True), ("0.47.0-alpha", "0.47.0-alpha.1", True),
         ("0.47.0-alpha.1", "0.47.0-alpha", False), ("0.47.0-rc.2", "0.47.0-rc.10", True), ("0.47.0-1", "0.47.0-alpha", True),
         ("0.47.0+build.5", "0.47.0", False), ("0.46.9+build.5", "0.47.0", True), ("0.46.9.1", "0.47.0", False),
         ("v0.46.9", "0.47.0", False), ("01.2.3", "2.0.0", False), ("0.46.9-", "0.47.0", False), ("0.46.9-rc..1", "0.47.0", False),
         ("0.46.9", "0.46.10", True), ("0.46.10", "0.46.10", False), ("0.0.1", "SET-AT-LANDING", False),
         # A pre-release cutoff (0.47.7-0) puts the release candidates of the
         # landing release at or above the line.
         ("0.47.7-rc.1", "0.47.7-0", False), ("0.47.7-0", "0.47.7-0", False), ("0.47.6", "0.47.7-0", True),
         ("0.47.6-rc.3", "0.47.7-0", True), ("0.47.7", "0.47.7-0", False), ("0.47.7-rc.1", "0.47.7", True)]
bad = [(v, f, w) for v, f, w in table if cda.older_than(v, f) != w or ks.older_than(v, f) != w]
ok(not bad, "check-daemon-asset.py and k2sign.py order %d versions alike, pre-releases below their release" % len(table), bad)
pb = open(write("legacy-rc", hd.daemon("x86_64", "0.47.0", ["legacy"])), "rb").read()
progs = [e for e in cda.embedded_elves(pb, 62) if e[2].encode() in pb]
for mod in (cda, ks):
    below = mod.helper_problems(pb, progs, mod.HELPERS_LINUX, "linux", "0.47.0-rc.1", "0.47.0", "x")[0]
    above = mod.helper_problems(pb, progs, mod.HELPERS_LINUX, "linux", "0.47.1-rc.1", "0.47.0", "x")[0]
    odd = mod.helper_problems(pb, progs, mod.HELPERS_LINUX, "linux", "0.46.9.1", "0.47.0", "x")[0]
    ok(below == [] and any("carries no K5_HELPER_REC records" in x for x in above) and any("carries no K5_HELPER_REC records" in x for x in odd),
       "%s: no records at 0.47.0-rc.1 (below 0.47.0) is accepted on its hash; at 0.47.1-rc.1, or an unreadable 0.46.9.1, records are required"
       % ("check-daemon-asset.py" if mod is cda else "k2sign.py"), (below, above, odd))
# A mark belongs to a helper only when it ends (its NUL included) inside the
# helper: one at the very end of a helper borrowing its NUL from the next byte is
# not, by all four checkers; the same mark ended inside the helper is.
import struct
def boundary(mark):
    parts = [(n, hd.helper(62, n, marks=[] if n == "ptyd" else None)) for n in hd.LINUX]
    p0 = parts[0][1]
    parts[0] = ("ptyd", p0[:len(p0) - len(mark)] + mark)
    b = hd.helper(62, "outer", marks=[], size=4096)
    for i, (_, x) in enumerate(parts):
        b += x + (b"\0" if i == 0 else b"")
    b += b"".join(b"K5_HELPER_REC v=1 name=%s sha256=%s;" % (n.encode(), hd.sha(x).encode()) for n, x in parts)
    return write("boundary-%d" % len(mark), b + b"\0K2_DAEMON_BUILD v=9.9.9 os=linux arch=x86_64;")
for mark, want in ((b"K5HELPER:v1:ptyd", ["k2-ptyd: the embedded program's name mark is not a K5HELPER v1 mark"]), (b"K5HELPER:v1:ptyd\0", [])):
    p = boundary(mark)
    b = open(p, "rb").read()
    progs = [e for e in cda.embedded_elves(b, 62) if e[2].encode() in b]
    got = {"check-daemon-asset.py": cda.check(p, "x86_64", V)[0],
           "k2sign.py": ks.helper_problems(b, progs, ks.HELPERS_LINUX, "linux", V, ks.FIRST_RECORDED_VERSION, "x")[0],
           "compute_release.py": cr.helper_problems(b, cr.elf_programs(b, 62), cr.HELPERS_LINUX, "linux"),
           "k2-signer": rust(p, "x86_64", V)[1]}
    ok(all(g == want for g in got.values()), "a ptyd ending in %s: %s by all four checkers" % (
        "its whole mark" if not want else "its mark without the NUL (the next byte a NUL)", "refused" if want else "accepted"), got)
# compute_release.py: each record is the helper the build reported (build-info <name>_sha256).
blob, shas = hd.embedded(62, [])
d = hd.helper(62, "outer", marks=[], size=4096) + blob + b"\0K2_DAEMON_BUILD v=9.9.9 os=linux arch=x86_64;"
p = write("k2-daemon-linux-x86_64", d)
info = dict(oauth="placeholder", **{n + "_sha256": s for n, s in shas.items()})
probs = []; cr.byte_checks(p, "k2-daemon-linux-x86_64", V, "x86_64", info, probs)
ok(probs == [], "compute_release.py: a daemon whose records are the build's helpers passes", probs)
bad = dict(info, export_sha256="1" * 64)
probs = []; cr.byte_checks(p, "k2-daemon-linux-x86_64", V, "x86_64", bad, probs)
ok(any("does not embed the k2-export the build reported" in x for x in probs), "compute_release.py: a record that isn't the reported k2-export: refused", probs)
probs = []; cr.byte_checks(write("k2-daemon-linux-x86_64", hd.daemon("x86_64", V, ["legacy"])), "k2-daemon-linux-x86_64", V, "x86_64", info, probs)
ok(any("carries no K5_HELPER_REC records" in x for x in probs), "compute_release.py: a daemon from this tree with no records: refused (no version line)", probs)

# k2sign.py, the standalone macOS daemon: helpers by name mark, never by position.
import struct
def macho(mark, size=8192, signed=True):
    h = bytearray(b"\xcf\xfa\xed\xfe") + struct.pack("<IIIIIII", 0x0100000C, 0, 2, 1 if signed else 0, 16 if signed else 0, 0, 0)
    if signed:
        h += struct.pack("<IIII", 0x1D, 16, size - 64, 64)
    body = bytearray(os.urandom(size - len(h)))
    if mark:
        t = b"K5HELPER:v1:" + mark.encode() + b"\0"
        body[128:128 + len(t)] = t
    return bytes(h) + bytes(body)
def macd(order, version=V, records=True, recname=None, extra=b""):
    hs = {n: macho(n) for n in ("ptyd", "export", "deskd")}
    b = macho(None, 4096, signed=False)
    for n in order:
        b += hs[n]
    for n in order:
        s = hd.sha(hs[n])
        b += (b"K5_HELPER_REC v=1 name=%s sha256=%s;" % ((recname or {}).get(n, n).encode(), s.encode())) if records else s.encode()
    return b + extra + b"\0K2_DAEMON_BUILD v=%s os=macos arch=aarch64;" % version.encode()
# The policy for mac_daemon_evidence: the K2 app alone; its test-flag
# check runs check-daemon-asset.py from this tree.
import types
CTX = types.SimpleNamespace(libexec=os.path.join(repo, "scripts/lib"))
POL = {"apple_team": "TEAMID0000", "mac_apps": "K2:dev.k2.app"}
for order in (("ptyd", "export"), ("export", "ptyd")):
    found = ks.mac_daemon_helpers(macd(order), V, app_id="dev.k2.app")
    names = sorted((n, i) for n, i, _ in found)
    marks = all(b"K5HELPER:v1:%s\0" % n.encode() in blob for n, _, blob in found)
    ok(names == [("export", "dev.k2.app.export"), ("ptyd", "dev.k2.app.ptyd")] and marks,
       "k2sign.py: ptyd and export embedded as %s: both found by name, each with its identifier" % "+".join(order), names)
    # mac_daemon_evidence: every helper written out and codesign-checked with its own identifier.
    calls = []
    # A program is "signed" as the identifier its own name mark names.
    def fake_codesign(ctx, pol, target, ident, deep=False):
        m = ks.HELPER_MARK_RE.findall(open(target, "rb").read())
        good = len(m) == 1 and ident == "dev.k2.app." + m[0].decode()
        if good:
            calls.append((m[0].decode(), ident))
        return good
    ks.codesign_ok = fake_codesign
    ks.write_file = lambda ctx, p, data, mode=0o600: open(p, "wb").write(data)
    ev = os.path.join(tmp, "ev-" + "-".join(order)); os.mkdir(ev)
    mp = write("mac-" + "-".join(order), macd(order))
    ks.mac_daemon_evidence(CTX, POL, V, mp, ev)
    ok(sorted(calls) == [("export", "dev.k2.app.export"), ("ptyd", "dev.k2.app.ptyd")],
       "k2sign.py: mac_daemon_evidence checks k2-ptyd as dev.k2.app.ptyd and k2-export as dev.k2.app.export (%s)" % "+".join(order), calls)
# Every program signed as its own mark names, except k2-export.
ks.codesign_ok = lambda ctx, pol, target, ident, deep=False: ident != "dev.k2.app.export" and \
    [ident] == ["dev.k2.app." + m.decode() for m in ks.HELPER_MARK_RE.findall(open(target, "rb").read())]
try:
    ks.mac_daemon_evidence(CTX, POL, V, write("mac-unsigned-export", macd(("ptyd", "export"))), os.path.join(tmp, "ev-ptyd-export"))
    ok(False, "k2sign.py: an export not signed as dev.k2.app.export: refused", "signed")
except ks.Refused as e:
    ok("the k2-export inside k2-daemon-macos-aarch64 is not signed by team TEAMID0000 as dev.k2.app.export" in str(e), "k2sign.py: an export not signed as dev.k2.app.export: refused", e)
def refused(b, want, version=V, first=None):
    try:
        ks.mac_daemon_helpers(b, version, first)
        return False, "accepted"
    except ks.Refused as e:
        return want in str(e), str(e)
for what, b, want in (
        ("records swapped", macd(("ptyd", "export"), recname={"ptyd": "export", "export": "ptyd"}), "k2-ptyd: the embedded program is marked k2-export"),
        ("export dropped", macd(("ptyd",)), "missing: no record for k2-export"),
        ("deskd embedded (never on macOS)", macd(("ptyd", "export", "deskd")), "extra record: deskd is not a helper the macos daemon embeds (ptyd, export)"),
        ("a mark in the daemon's own bytes", macd(("ptyd", "export"), extra=b"K5HELPER:v1:ptyd\0"), "the daemon's own bytes hold a helper name mark"),
        ("no records at FIRST_RECORDED_VERSION", macd(("ptyd",), records=False), "carries no K5_HELPER_REC records")):
    good, why = refused(b, want)
    ok(good, "k2sign.py refuses a macOS daemon with %s" % what, why)
old = ks.mac_daemon_helpers(macd(("ptyd",), version="0.47.0", records=False), "0.47.0", "0.47.1")
ok(old == [], "k2sign.py: an older macOS daemon with no records: accepted, its helpers told apart by their identifiers alone", old)
good, why = refused(macho(None, 4096, signed=False) + b"\0K2_DAEMON_BUILD v=0.47.0 os=macos arch=aarch64;", "embeds no k2-ptyd (with its sha256)", "0.47.0", "0.47.1")
ok(good, "k2sign.py: an older macOS daemon with nothing embedded: the plain words", why)
open(os.path.join(tmp, "mac-good"), "wb").write(macd(("export", "ptyd")))
print("PY-SUMMARY %d passed, %d failed" % (npass, nfail))
sys.exit(1 if nfail else 0)
PY
)"; then
    printf '%s\n' "$out" | grep -v '^PY-SUMMARY'
    n="$(printf '%s\n' "$out" | sed -n 's/^PY-SUMMARY \([0-9]*\) passed, 0 failed$/\1/p')"
    [ -n "$n" ] && npass=$((npass + n)) || fail "no PY-SUMMARY line" "$out"
else
    printf '%s\n' "$out" >&2
    fail "the Python checks (above)" ""
fi

echo "== linux-ptyd-embed.sh: the files a build embedded, and the daemon's helper set =="
HD="$FIX/helper_daemon.py"
mkdir -p "$tmp/emb"
for n in ptyd export deskd; do python3 -I "$HD" helper "$tmp/emb/k2-$n" x86_64 "$n"; done
python3 -I "$HD" helper "$tmp/emb/k2-ptyd-two" x86_64 ptyd two-marks
python3 -I "$HD" helper "$tmp/emb/k2-ptyd-none" x86_64 ptyd no-mark
python3 -I "$HD" helper "$tmp/emb/k2-pane" x86_64 pane
# mkemb <out> <name=file>... [-- raw bytes to append]: a daemon embedding the
# files under those record names (build.rs's layout).
mkemb() {
    python3 -I - "$@" <<'PY2'
import hashlib, sys
out, rest = sys.argv[1], sys.argv[2:]
extra = b""
if "--" in rest:
    extra = rest[rest.index("--") + 1].encode().replace(b"\\0", b"\0"); rest = rest[:rest.index("--")]
parts = [(a.split("=", 1)[0], open(a.split("=", 1)[1], "rb").read()) for a in rest]
b = b"\x7fELF" + b"\x11" * 4092
b += b"".join(x for _, x in parts)
b += b"".join(b"K5_HELPER_REC v=1 name=%s sha256=%s;" % (n.encode(), hashlib.sha256(x).hexdigest().encode()) for n, x in parts)
open(out, "wb").write(b + extra + b"\0K2_DAEMON_BUILD v=9.9.9 os=linux arch=x86_64;")
PY2
}
E="$tmp/emb"
embeds() { # <daemon> [ptyd file] [export file] [deskd file] [platform]: every assert, as build-linux-bins.sh runs them
    bash -c 'set -euo pipefail; source "$1/scripts/linux-ptyd-embed.sh"
        export K2_PTYD_EMBED="$3" K2_EXPORT_EMBED="$4" K2_DESKD_EMBED="$5"
        assert_daemon_embeds_ptyd "$2"; assert_daemon_embeds_export "$2"
        [ "$6" = macos ] || assert_daemon_embeds_deskd "$2"
        assert_daemon_helper_set "$2" "$6"' _ "$REPO" "$1" "${2:-$E/k2-ptyd}" "${3:-$E/k2-export}" "${4:-$E/k2-deskd}" "${5:-linux}"
}
mkemb "$tmp/e-good" ptyd="$E/k2-ptyd" export="$E/k2-export" deskd="$E/k2-deskd"
out="$(embeds "$tmp/e-good" 2>&1)" && [[ "$out" == *"names and hashes its linux helpers (ptyd export deskd)"* ]] \
    && pass "a Linux daemon with ptyd, export and deskd, each named and hashed, passes every assert" || fail "embed good" "$out"
mkemb "$tmp/e-mac" ptyd="$E/k2-ptyd" export="$E/k2-export"
out="$(embeds "$tmp/e-mac" "" "" "" macos 2>&1)" && pass "a macOS daemon with ptyd and export passes assert_daemon_helper_set macos" || fail "embed macos" "$out"
expect_fail() { # <what> <want> <cmd...>
    local what="$1" want="$2" out rc=0; shift 2
    out="$("$@" 2>&1)" || rc=$?
    [ "$rc" != 0 ] && [[ "$out" == *"$want"* ]] && pass "refused: $what" || fail "$what (rc=$rc)" "$out"
}
expect_fail "the macOS set on a Linux daemon (deskd is extra there)" "a macos daemon names exactly [export ptyd]" embeds "$tmp/e-good" "" "" "" macos
mkemb "$tmp/e-nodeskd" ptyd="$E/k2-ptyd" export="$E/k2-export"
expect_fail "a Linux daemon without deskd" "does not embed k2-deskd" embeds "$tmp/e-nodeskd"
expect_fail "a Linux daemon without deskd (the set alone)" "names helpers [export ptyd] in 2 K5_HELPER_REC record(s); a linux daemon names exactly [deskd export ptyd]" \
    bash -c 'source "$1/scripts/linux-ptyd-embed.sh"; assert_daemon_helper_set "$2" linux' _ "$REPO" "$tmp/e-nodeskd"
mkemb "$tmp/e-swap" ptyd="$E/k2-export" export="$E/k2-ptyd" deskd="$E/k2-deskd"
expect_fail "ptyd and export swapped in the records" "does not carry exactly one record K5_HELPER_REC v=1 name=ptyd" embeds "$tmp/e-swap"
mkemb "$tmp/e-two" ptyd="$E/k2-ptyd-two" export="$E/k2-export" deskd="$E/k2-deskd"
expect_fail "a ptyd carrying two marks" "carries 2 K5HELPER marks" embeds "$tmp/e-two" "$E/k2-ptyd-two"
mkemb "$tmp/e-none" ptyd="$E/k2-ptyd-none" export="$E/k2-export" deskd="$E/k2-deskd"
expect_fail "a ptyd with no mark" "carries 0 K5HELPER marks" embeds "$tmp/e-none" "$E/k2-ptyd-none"
mkemb "$tmp/e-mis" ptyd="$E/k2-export" export="$E/k2-export" deskd="$E/k2-deskd"
expect_fail "export's file given as ptyd" "not exactly one K5HELPER:v1:ptyd" embeds "$tmp/e-mis" "$E/k2-export"
mkemb "$tmp/e-extra" ptyd="$E/k2-ptyd" export="$E/k2-export" deskd="$E/k2-deskd" pane="$E/k2-pane"
expect_fail "an extra recorded helper" "names helpers [deskd export pane ptyd]" embeds "$tmp/e-extra"
mkemb "$tmp/e-out" ptyd="$E/k2-ptyd" export="$E/k2-export" deskd="$E/k2-deskd" -- 'K5HELPER:v1:ptyd\0'
expect_fail "a mark in the daemon's own bytes" "a mark outside the helpers" embeds "$tmp/e-out"
expect_fail "an unknown platform" "platform is linux or macos" bash -c 'source "$1/scripts/linux-ptyd-embed.sh"; assert_daemon_helper_set "$2" windows' _ "$REPO" "$tmp/e-good"

echo "== every daemon build embeds and checks its platform's whole set =="
for f in scripts/ci/build-linux-bins.sh packaging/arch/PKGBUILD .github/workflows/daemon-binaries.yml scripts/package-daemon-deb.sh; do
    missing=""
    for w in k2_ptyd_build_for_embed k2_export_build_for_embed k2_deskd_build_for_embed \
        assert_daemon_embeds_ptyd assert_daemon_embeds_export assert_daemon_embeds_deskd; do
        grep -qE "^[[:space:]]*(&&[[:space:]]*)?$w( |\$)" "$REPO/$f" || missing="$missing $w"
    done
    grep -qE '^[[:space:]]*assert_daemon_helper_set .* linux$' "$REPO/$f" || missing="$missing assert_daemon_helper_set-linux"
    [ -z "$missing" ] && pass "$f builds ptyd, export and deskd for the daemon and checks the Linux set" || fail "$f is missing:$missing"
done
n="$(grep -cE '^[[:space:]]*assert_daemon_helper_set .* macos \|\| exit 1$' "$REPO/scripts/macos-daemon-helper-app.sh" || true)"
[ "$n" = 2 ] && pass "both standalone macOS daemon builds check the macOS set" || fail "macos-daemon-helper-app.sh checks the macOS set $n times, want 2"
n="$(grep -cE '^[[:space:]]*bash "[^"]*/tests/release/own-daemon-checkers.sh" macos .* \|\| exit 1$' "$REPO/scripts/macos-daemon-helper-app.sh" || true)"
[ "$n" = 2 ] && pass "both standalone macOS daemon builds run k2sign.py's finder on the real daemon (own-daemon-checkers.sh macos)" || fail "macos-daemon-helper-app.sh runs own-daemon-checkers.sh macos $n times, want 2"

echo "== own-daemon-checkers.sh: this tree's own daemon passes them all, records required =="
TV="$(sed -n 's/^  "version": "\([0-9][0-9A-Za-z.+-]*\)",$/\1/p' "$REPO/package.json")"
[ -n "$TV" ] || { echo "FAIL: no version in package.json" >&2; exit 1; }
python3 -I "$HD" daemon "$tmp/own-x86_64" x86_64 "$TV"
python3 -I "$HD" daemon "$tmp/own-aarch64" aarch64 "$TV"
for a in x86_64 aarch64; do
    out="$(bash "$REPO/tests/release/own-daemon-checkers.sh" linux "$tmp/own-$a" "$a" "$TV" 2>&1)" \
        && [[ "$out" == *": 4 checkers passed"* ]] && pass "a $a daemon at this tree's version (v$TV) passes all four Linux checkers" || fail "own $a" "$out"
done
python3 -I "$HD" daemon "$tmp/own-legacy" x86_64 "$TV" legacy
expect_fail "this tree's version without records (whatever FIRST_RECORDED_VERSION says)" "k2-signer refuses" \
    bash "$REPO/tests/release/own-daemon-checkers.sh" linux "$tmp/own-legacy" x86_64 "$TV"
out="$(bash "$REPO/tests/release/own-daemon-checkers.sh" macos "$tmp/mac-good" 9.9.9 2>&1)" \
    && [[ "$out" == *": 2 checkers passed"* ]] && pass "a macOS daemon passes k2sign.py's finder and the macOS helper set" || fail "own macos" "$out"

# A release candidate (release.sh <x.y.z-rc.N> --dry-run): its daemon's
# -rc.N marker is read by every checker, k2-signer included, and the dry
# run's own step (release-dry.sh's k2dry_linux_sign_rehearsal, the real
# own-daemon-checkers.sh) passes it.
python3 -I "$HD" daemon "$tmp/own-rc" x86_64 0.47.7-rc.1
out="$(bash "$REPO/tests/release/own-daemon-checkers.sh" linux "$tmp/own-rc" x86_64 0.47.7-rc.1 2>&1)" \
    && [[ "$out" == *": 4 checkers passed"* ]] && pass "a 0.47.7-rc.1 daemon passes all four Linux checkers, k2-signer reading its -rc.1 marker" || fail "own rc" "$out"
dr="$tmp/dry-rc"; mkdir -p "$dr/scripts" "$dr/tests/release" "$dr/dist" "$dr/run"
for d in lib ci k2sign; do ln -s "$REPO/scripts/$d" "$dr/scripts/$d"; done
ln -s "$REPO/scripts/linux-ptyd-embed.sh" "$dr/scripts/linux-ptyd-embed.sh"
ln -s "$REPO/tests/release/own-daemon-checkers.sh" "$dr/tests/release/own-daemon-checkers.sh"
# The OAuth bake check needs the real client values: stubbed (it is not what this tests).
printf 'assert_daemon_oauth_not_placeholder() { return 0; }\n' > "$dr/scripts/require-mail-oauth-build-env.sh"
cp "$tmp/own-rc" "$dr/dist/k2-daemon-linux-x86_64"
out="$(PROJECT_DIR="$dr" DIST_DIR="$dr/dist" VERSION=0.47.7-rc.1 K2_LINUX_BUILDS=compute K2_RELEASE_DRY_RUN_DIR="$dr/run" \
    K2_SKIP_ROOT_HELPER_SIGN=1 K2_SKIP_K2_NODE_SIGN=1 K2_SKIP_APP_ENGINE_SIGN=1 bash -c '
    source "$PROJECT_DIR/scripts/lib/release-dry.sh"
    DAEMON_SIGN_ARGS=(); ROOT_KEY_SIGN_ARGS=(); failed=0
    k2dry_would() { :; }; k2dry_skip() { :; }; k2_ci_client() { return 0; }
    k2dry_fail() { echo "DRY FAIL: $*"; failed=1; }
    k2dry_linux_sign_rehearsal; exit $failed' 2>&1)" \
    && [[ "$out" == *"k2-daemon-linux-x86_64: every embedded-helper checker passes it, records required"* ]] \
    && pass "release.sh 0.47.7-rc.1 --dry-run's own-daemon-checkers step (k2dry_linux_sign_rehearsal) passes the candidate's daemon" || fail "dry run rc" "$out"
echo
echo "embedded-helpers.sh: $npass passed, $nfail failed"
[ "$nfail" -eq 0 ]
