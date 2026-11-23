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
assert first["LINUX"] == ["ptyd", "export", "deskd", "pane"] and first["MACOS"] == ["ptyd", "export", "pane"] and first["MACOS_APP"] == [], first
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
prf = {}
for f in ("crates/k2-signer/src/k2daemon.rs", "scripts/lib/check-daemon-asset.py", "scripts/k2sign/k2sign.py"):
    s = open(os.path.join(repo, f)).read()
    m = re.findall(r'^(?:pub const )?PANE_REQUIRED_FROM(?:: &str)? = "([^"]*)"', s, re.M)
    assert len(m) == 1, "%s: one PANE_REQUIRED_FROM, found %s" % (f, m)
    prf[f] = m[0]
    lines = re.findall(r'^(?:pub const )?REQUIRED_FROM(?:: &\[\(&str, &str\)\])? = (.*)$', s, re.M)
    assert len(lines) == 1 and re.findall(r'"([a-z0-9-]+)", PANE_REQUIRED_FROM', lines[0]) == ["pane"], \
        "%s: REQUIRED_FROM must name only the pane, by PANE_REQUIRED_FROM: %s" % (f, lines)
assert len(set(prf.values())) == 1, "PANE_REQUIRED_FROM differs: %s" % prf
pv = list(prf.values())[0]
assert pv == "SET-AT-LANDING" or re.match(VER, pv), "PANE_REQUIRED_FROM is neither the placeholder nor a version: %r" % pv
# Each macOS helper signs as <app id>.<name> by helper_id: the pane as
# dev.k2.app.pane in the K2 app.
ks_src = open(os.path.join(repo, "scripts/k2sign/k2sign.py")).read()
hid = ks_src[ks_src.index("\ndef helper_id(app_id, name):"):]
assert hid.split("\ndef ")[1].rstrip().endswith('return "%s.%s" % (app_id, name)'), "k2sign.py helper_id must be <app id>.<name>"
# The placeholder's text, the same in all five readers: k2daemon.rs's
# PLACEHOLDER (its release-build guard compares against it), the two Python
# checkers' values while unset, install.sh's two refusal greps, and this
# test. No reader still holds an older spelling.
ph = re.findall(r'^const PLACEHOLDER: &str = "([^"]*)";$', open(os.path.join(repo, "crates/k2-signer/src/k2daemon.rs")).read(), re.M)
assert ph == ["SET-AT-LANDING"], "k2daemon.rs PLACEHOLDER: %s" % ph
for val in (v, pv):
    assert val == ph[0] or re.match(VER, val), "a constant is neither the placeholder nor a version: %r" % val
inst = open(os.path.join(repo, "scripts/k2sign/install.sh")).read()
for c in ("FIRST_RECORDED_VERSION", "PANE_REQUIRED_FROM"):
    assert inst.count("grep -q '^%s = \"%s\"'" % (c, ph[0])) == 1, "install.sh does not refuse %s's placeholder %r" % (c, ph[0])
for f in ("crates/k2-signer/src/k2daemon.rs", "scripts/lib/check-daemon-asset.py", "scripts/k2sign/k2sign.py", "scripts/ci/compute_release.py", "scripts/k2sign/install.sh"):
    assert "K2-SETS-AT-LANDING" not in open(os.path.join(repo, f)).read(), "%s still holds the old placeholder spelling" % f
print("lists %s; FIRST_RECORDED_VERSION %s and PANE_REQUIRED_FROM %s in all three; placeholder %s in all five readers" % (first, v, pv, ph[0]))
PY
)"; then pass "the five checkers' inline lists are identical per platform, and the version line is one value: $out"; else fail "list identity" "$out"; fi
for c in FIRST_RECORDED_VERSION PANE_REQUIRED_FROM; do
    frv="$(sed -n "s/^$c = \"\(.*\)\"\$/\1/p" "$REPO/scripts/lib/check-daemon-asset.py")"
    guard="$(grep -o "grep -q '^$c [^']*'" "$REPO/scripts/k2sign/install.sh" | head -1 | sed "s/^grep -q '//; s/'\$//")"
    if [ -n "$guard" ] && [ -n "$frv" ] && { [ "$frv" != SET-AT-LANDING ] || { grep -q "$guard" "$REPO/scripts/lib/check-daemon-asset.py" && grep -q "$guard" "$REPO/scripts/k2sign/k2sign.py"; }; }; then
        pass "install.sh's $c placeholder guard ('$guard') matches the placeholder line in both pinned Python checkers"
    else
        fail "install.sh $c placeholder guard" "guard=$guard value=$frv"
    fi
done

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
    (["extra"], "extra record: spare is not a helper the linux daemon embeds (ptyd, export, deskd, pane)"),
    (["drop-pane"], "missing: no record for k2-pane"),
    (["dup"], "extra record: two records name ptyd"),
    (["mismatch"], "k2-ptyd: the embedded program is marked k2-export (swapped or mislabelled)"),
    (["two-marks"], "k2-ptyd: the embedded program carries 2 name marks, not exactly one"),
    (["wrong-hash"], "k2-deskd: no embedded program has the recorded sha256 0000"),
    (["outside-mark"], "the daemon's own bytes hold a helper name mark at offset"),
    (["stray"], "whose hash the daemon carries has no record"),
    (["legacy"], "carries no K5_HELPER_REC records: a daemon at v9.9.9 must name every embedded helper (ptyd, export, deskd, pane)"),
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
# The pane has its own line (PANE_REQUIRED_FROM): a daemon built between the
# S2b-1 and S2b-2 landings has records but no pane, and must still sign.
np = write("nopane-0.47.0", hd.daemon("x86_64", "0.47.0", ["drop-pane"]))
np1 = write("nopane-0.47.1", hd.daemon("x86_64", "0.47.1", ["drop-pane"]))
line = (("pane", "0.47.1"),)
for mod, label in ((cda, "check-daemon-asset.py"), (ks, "k2sign.py")):
    for path, v, want in ((np, "0.47.0", []), (np1, "0.47.1", ["missing: no record for k2-pane"])):
        b = open(path, "rb").read()
        progs = [e for e in cda.embedded_elves(b, 62) if e[2].encode() in b]
        got = mod.helper_problems(b, progs, mod.HELPERS_LINUX, "linux", v, "0.0.1", "x", line)[0]
        ok(got == want, "%s: no pane at v%s with the pane required from 0.47.1: %s" % (label, v, "accepted" if not want else "refused"), got)
    b = open(np, "rb").read()
    progs = [e for e in cda.embedded_elves(b, 62) if e[2].encode() in b]
    got = mod.helper_problems(b, progs, mod.HELPERS_LINUX, "linux", "0.47.0", "0.0.1", "x", ())[0]
    ok(got == ["missing: no record for k2-pane"], "%s: with no line (--require-records), the pane is always required" % label, got)
ok(cda.check(np, "x86_64", "0.47.0", "0.0.1", line)[0] == [] and cda.check(np1, "x86_64", "0.47.1", "0.0.1", line)[0] == ["missing: no record for k2-pane"],
   "check-daemon-asset.py's check(): the same line, either side")
rc, out = cli(np, "x86_64", "0.47.0", "--require-records")
ok(rc == 1 and "missing: no record for k2-pane" in out, "check-daemon-asset.py --require-records wants the pane whatever the constant says", out)
same_default = (cda.check(np, "x86_64", "0.47.0")[0] == ["missing: no record for k2-pane"]) == (not cda.older_than("0.47.0", cda.PANE_REQUIRED_FROM))
rrc, rp = rust(np, "x86_64", "0.47.0")
ok(same_default and (rp == cda.check(np, "x86_64", "0.47.0")[0]),
   "the constant itself: check-daemon-asset.py and k2-signer agree on a pane-less 0.47.0 daemon (the placeholder: refused)", (rp, cda.check(np, "x86_64", "0.47.0")[0]))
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
    hs = {n: macho(n) for n in ("ptyd", "export", "deskd", "pane")}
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
for order in (("ptyd", "export", "pane"), ("pane", "export", "ptyd")):
    found = ks.mac_daemon_helpers(macd(order), V, app_id="dev.k2.app")
    names = sorted((n, i) for n, i, _ in found)
    marks = all(b"K5HELPER:v1:%s\0" % n.encode() in blob for n, _, blob in found)
    ok(names == [("export", "dev.k2.app.export"), ("pane", "dev.k2.app.pane"), ("ptyd", "dev.k2.app.ptyd")] and marks,
       "k2sign.py: ptyd, export and the pane embedded as %s: each found by name, with its identifier" % "+".join(order), names)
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
    ok(sorted(calls) == [("export", "dev.k2.app.export"), ("pane", "dev.k2.app.pane"), ("ptyd", "dev.k2.app.ptyd")],
       "k2sign.py: mac_daemon_evidence checks k2-ptyd, k2-export and the pane, each with its own identifier (%s)" % "+".join(order), calls)
# Every program signed as its own mark names, except k2-export.
ks.codesign_ok = lambda ctx, pol, target, ident, deep=False: ident != "dev.k2.app.export" and \
    [ident] == ["dev.k2.app." + m.decode() for m in ks.HELPER_MARK_RE.findall(open(target, "rb").read())]
try:
    ks.mac_daemon_evidence(CTX, POL, V, write("mac-unsigned-export", macd(("ptyd", "export", "pane"))), os.path.join(tmp, "ev-ptyd-export-pane"))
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
        ("records swapped", macd(("ptyd", "export", "pane"), recname={"ptyd": "export", "export": "ptyd"}), "k2-ptyd: the embedded program is marked k2-export"),
        ("export dropped", macd(("ptyd", "pane")), "missing: no record for k2-export"),
        ("the pane dropped (the placeholder: required)", macd(("ptyd", "export")), "missing: no record for k2-pane"),
        ("deskd embedded (never on macOS)", macd(("ptyd", "export", "pane", "deskd")), "extra record: deskd is not a helper the macos daemon embeds (ptyd, export, pane)"),
        ("a mark in the daemon's own bytes", macd(("ptyd", "export", "pane"), extra=b"K5HELPER:v1:ptyd\0"), "the daemon's own bytes hold a helper name mark"),
        ("no records at FIRST_RECORDED_VERSION", macd(("ptyd",), records=False), "carries no K5_HELPER_REC records")):
    good, why = refused(b, want)
    ok(good, "k2sign.py refuses a macOS daemon with %s" % what, why)
between = ks.mac_daemon_helpers(macd(("ptyd", "export"), version="0.47.0"), "0.47.0", "0.0.1", (("pane", "0.47.1"),))
ok(sorted(n for n, _, _ in between) == ["export", "ptyd"], "k2sign.py: a macOS daemon below the pane's line without one: found and accepted", between)
# The constant itself, both ways: a pane-less 0.47.1 daemon is refused
# exactly when 0.47.1 is not below PANE_REQUIRED_FROM (the placeholder:
# always), and otherwise accepted.
good, why = refused(macd(("ptyd", "export"), version="0.47.1"), "missing: no record for k2-pane", "0.47.1")
want_refused = not ks.older_than("0.47.1", ks.PANE_REQUIRED_FROM)
ok(good == want_refused and (good or why == "accepted"),
   "k2sign.py: a pane-less 0.47.1 macOS daemon is %s by PANE_REQUIRED_FROM (%s)" % ("refused" if want_refused else "accepted", ks.PANE_REQUIRED_FROM), why)
old = ks.mac_daemon_helpers(macd(("ptyd",), version="0.47.0", records=False), "0.47.0", "0.47.1")
ok(old == [], "k2sign.py: an older macOS daemon with no records: accepted, its helpers told apart by their identifiers alone", old)
good, why = refused(macho(None, 4096, signed=False) + b"\0K2_DAEMON_BUILD v=0.47.0 os=macos arch=aarch64;", "embeds no k2-ptyd (with its sha256)", "0.47.0", "0.47.1")
ok(good, "k2sign.py: an older macOS daemon with nothing embedded: the plain words", why)
open(os.path.join(tmp, "mac-good"), "wb").write(macd(("export", "pane", "ptyd")))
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
python3 -I "$HD" helper "$tmp/emb/k2-spare" x86_64 spare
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
embeds() { # <daemon> [ptyd file] [export file] [deskd file] [platform] [pane file]: every assert, as build-linux-bins.sh runs them
    bash -c 'set -euo pipefail; source "$1/scripts/linux-ptyd-embed.sh"
        export K2_PTYD_EMBED="$3" K2_EXPORT_EMBED="$4" K2_DESKD_EMBED="$5" K2_PANE_EMBED="$7"
        assert_daemon_embeds_ptyd "$2"; assert_daemon_embeds_export "$2"
        [ "$6" = macos ] || assert_daemon_embeds_deskd "$2"
        assert_daemon_embeds_pane "$2"
        assert_daemon_helper_set "$2" "$6"' _ "$REPO" "$1" "${2:-$E/k2-ptyd}" "${3:-$E/k2-export}" "${4:-$E/k2-deskd}" "${5:-linux}" "${6:-$E/k2-pane}"
}
mkemb "$tmp/e-good" ptyd="$E/k2-ptyd" export="$E/k2-export" deskd="$E/k2-deskd" pane="$E/k2-pane"
out="$(embeds "$tmp/e-good" 2>&1)" && [[ "$out" == *"names and hashes its linux helpers (ptyd export deskd pane)"* ]] \
    && pass "a Linux daemon with ptyd, export, deskd and the pane, each named and hashed, passes every assert" || fail "embed good" "$out"
mkemb "$tmp/e-mac" ptyd="$E/k2-ptyd" export="$E/k2-export" pane="$E/k2-pane"
out="$(embeds "$tmp/e-mac" "" "" "" macos 2>&1)" && pass "a macOS daemon with ptyd, export and the pane passes assert_daemon_helper_set macos" || fail "embed macos" "$out"
mkemb "$tmp/e-nopane" ptyd="$E/k2-ptyd" export="$E/k2-export" deskd="$E/k2-deskd"
expect_fail() { # <what> <want> <cmd...>
    local what="$1" want="$2" out rc=0; shift 2
    out="$("$@" 2>&1)" || rc=$?
    [ "$rc" != 0 ] && [[ "$out" == *"$want"* ]] && pass "refused: $what" || fail "$what (rc=$rc)" "$out"
}
expect_fail "a Linux daemon without the pane" "does not embed the agent pane" embeds "$tmp/e-nopane"
expect_fail "a Linux daemon without the pane (the set alone: this tree's daemon always has it)" "names helpers [deskd export ptyd] in 3 K5_HELPER_REC record(s); a linux daemon names exactly [deskd export pane ptyd]" \
    bash -c 'source "$1/scripts/linux-ptyd-embed.sh"; assert_daemon_helper_set "$2" linux' _ "$REPO" "$tmp/e-nopane"
mkemb "$tmp/e-pane-as-ptyd" ptyd="$E/k2-ptyd" export="$E/k2-export" deskd="$E/k2-deskd" pane="$E/k2-pane"
expect_fail "the pane given as ptyd's file" "not exactly one K5HELPER:v1:ptyd" embeds "$tmp/e-pane-as-ptyd" "$E/k2-pane"
# A stub-driver pane is never nested in K2 Daemon.app: the macOS assemble
# step refuses it by its marker before it copies anything.
python3 -I "$HD" helper "$tmp/emb/k2-pane-stub" x86_64 pane
printf 'PANE_STUB_DRIVER_TEST_BUILD_7f3a91' >> "$tmp/emb/k2-pane-stub"
sa="$tmp/stub-app"; mkdir -p "$sa/K2.app/Contents" "$sa/src"
for b in k2-daemon k2-ptyd k2-export k2-deckrender k2-scenerender; do printf 'x' > "$sa/src/$b"; chmod +x "$sa/src/$b"; done
chmod +x "$tmp/emb/k2-pane-stub"
expect_fail "a stub-driver pane at the macOS assemble step" "is a stub-driver test build; it must never ship" \
    bash -c 'PROJECT_DIR="$1"; source "$1/scripts/macos-daemon-helper-app.sh"; s="$2/src"
        k2_daemon_helper_assemble "$2/K2.app" "$s/k2-daemon" "$s/k2-ptyd" "$s/k2-export" "$s/k2-deckrender" "$s/k2-scenerender" "$3"' _ "$REPO" "$sa" "$tmp/emb/k2-pane-stub"
[ ! -e "$sa/K2.app/Contents/Helpers" ] && pass "and nothing was assembled" || fail "stub assemble" "$(ls -R "$sa/K2.app" | head)"
expect_fail "the macOS set on a Linux daemon (deskd is extra there)" "a macos daemon names exactly [export pane ptyd]" embeds "$tmp/e-good" "" "" "" macos
mkemb "$tmp/e-nodeskd" ptyd="$E/k2-ptyd" export="$E/k2-export" pane="$E/k2-pane"
expect_fail "a Linux daemon without deskd" "does not embed k2-deskd" embeds "$tmp/e-nodeskd"
expect_fail "a Linux daemon without deskd (the set alone)" "names helpers [export pane ptyd] in 3 K5_HELPER_REC record(s); a linux daemon names exactly [deskd export pane ptyd]" \
    bash -c 'source "$1/scripts/linux-ptyd-embed.sh"; assert_daemon_helper_set "$2" linux' _ "$REPO" "$tmp/e-nodeskd"
mkemb "$tmp/e-swap" ptyd="$E/k2-export" export="$E/k2-ptyd" deskd="$E/k2-deskd" pane="$E/k2-pane"
expect_fail "ptyd and export swapped in the records" "does not carry exactly one record K5_HELPER_REC v=1 name=ptyd" embeds "$tmp/e-swap"
mkemb "$tmp/e-two" ptyd="$E/k2-ptyd-two" export="$E/k2-export" deskd="$E/k2-deskd" pane="$E/k2-pane"
expect_fail "a ptyd carrying two marks" "carries 2 K5HELPER marks" embeds "$tmp/e-two" "$E/k2-ptyd-two"
mkemb "$tmp/e-none" ptyd="$E/k2-ptyd-none" export="$E/k2-export" deskd="$E/k2-deskd" pane="$E/k2-pane"
expect_fail "a ptyd with no mark" "carries 0 K5HELPER marks" embeds "$tmp/e-none" "$E/k2-ptyd-none"
mkemb "$tmp/e-mis" ptyd="$E/k2-export" export="$E/k2-export" deskd="$E/k2-deskd" pane="$E/k2-pane"
expect_fail "export's file given as ptyd" "not exactly one K5HELPER:v1:ptyd" embeds "$tmp/e-mis" "$E/k2-export"
mkemb "$tmp/e-extra" ptyd="$E/k2-ptyd" export="$E/k2-export" deskd="$E/k2-deskd" pane="$E/k2-pane" spare="$E/k2-spare"
expect_fail "an extra recorded helper" "names helpers [deskd export pane ptyd spare]" embeds "$tmp/e-extra"
mkemb "$tmp/e-out" ptyd="$E/k2-ptyd" export="$E/k2-export" deskd="$E/k2-deskd" pane="$E/k2-pane" -- 'K5HELPER:v1:ptyd\0'
expect_fail "a mark in the daemon's own bytes" "a mark outside the helpers" embeds "$tmp/e-out"
expect_fail "an unknown platform" "platform is linux or macos" bash -c 'source "$1/scripts/linux-ptyd-embed.sh"; assert_daemon_helper_set "$2" windows' _ "$REPO" "$tmp/e-good"

echo "== k2_pane_build: the one way the pane is built (stub cargo) =="
pb="$tmp/pane-build"; mkdir -p "$pb/stub" "$pb/target/release" "$pb/cc"
# cargo plays the pane's build: k5-agent lands in the target folder holding
# the CARGO_ENCODED_RUSTFLAGS it was given (STUB_PANE_STUB=1: a stub-driver
# build, carrying its marker). Every call is logged.
cat > "$pb/stub/cargo" <<'EOF'
#!/usr/bin/env bash
echo "$* rustflags=${CARGO_ENCODED_RUSTFLAGS:-none}" >> "$PB/calls"
out="${CARGO_TARGET_DIR:-target}/release/k5-agent"
mkdir -p "$(dirname "$out")"
printf 'pane rustflags=%s ' "${CARGO_ENCODED_RUSTFLAGS:-none}" > "$out"
[ "${STUB_PANE_STUB:-0}" = 1 ] && printf 'PANE_STUB_DRIVER_TEST_BUILD_7f3a91' >> "$out"
chmod +x "$out"
EOF
chmod +x "$pb/stub/cargo"
paneb() { # [env...]: k2_pane_build with build-paths.sh and linux-ptyd-embed.sh sourced, as build-linux-bins.sh has them
    env PB="$pb" CARGO_TARGET_DIR="$pb/target" PATH="$pb/stub:$PATH" "$@" bash -c 'set -euo pipefail
        source "$1/scripts/lib/build-paths.sh"; source "$1/scripts/linux-ptyd-embed.sh"
        k2_pane_build; echo "built: $K2_PANE_BUILT"' _ "$REPO"
}
: > "$pb/calls"
out="$(paneb 2>&1)" && [[ "$out" == *"built: $pb/target/release/k5-agent"* ]] && grep -qx -- "build --release -p k5-agent --bin k5-agent rustflags=none" "$pb/calls" \
    && pass "with build-paths.sh sourced and no maps set up (build-linux-bins.sh, build-local.sh), it builds unmapped" || fail "pane build, no maps" "$out / $(cat "$pb/calls")"
: > "$pb/calls"
out="$(paneb K2_RELEASE_RUSTFLAGS="--remap-path-prefix=/x=/y" K2_RELEASE_CC_DIR="$pb/cc" 2>&1)" && grep -qx -- "build --release -p k5-agent --bin k5-agent rustflags=--remap-path-prefix=/x=/y" "$pb/calls" \
    && pass "with the maps set up (the macOS app build), it builds under them" || fail "pane build, maps" "$out / $(cat "$pb/calls")"
: > "$pb/calls"
expect_fail "path maps half set up" "the release path maps are half set up" paneb K2_RELEASE_RUSTFLAGS="--remap-path-prefix=/x=/y"
[ ! -s "$pb/calls" ] && pass "and nothing was built" || fail "half maps built" "$(cat "$pb/calls")"
expect_fail "a stub-driver build of the pane" "is a stub-driver test build; it never ships" paneb STUB_PANE_STUB=1

echo "== every daemon build embeds and checks its platform's whole set =="
# whole_set FILE: what of the Linux embed builds and checks FILE lacks.
whole_set() {
    local missing="" w
    for w in k2_ptyd_build_for_embed k2_export_build_for_embed k2_deskd_build_for_embed k2_pane_build_for_embed \
        assert_daemon_embeds_ptyd assert_daemon_embeds_export assert_daemon_embeds_deskd assert_daemon_embeds_pane; do
        grep -qE "^[[:space:]]*(&&[[:space:]]*)?$w( |\$)" "$1" || missing="$missing $w"
    done
    grep -qE '^[[:space:]]*assert_daemon_helper_set .* linux$' "$1" || missing="$missing assert_daemon_helper_set-linux"
    printf '%s' "$missing"
}
for f in scripts/ci/build-linux-bins.sh packaging/arch/PKGBUILD .github/workflows/daemon-binaries.yml scripts/package-daemon-deb.sh \
    templates/distributor/pipeline/driver.sh; do
    missing="$(whole_set "$REPO/$f")"
    [ -z "$missing" ] && pass "$f builds ptyd, export, deskd and the pane for the daemon and checks the Linux set" || fail "$f is missing:$missing"
done
grep -v '^[[:space:]]*k2_pane_build_for_embed ' "$REPO/templates/distributor/pipeline/driver.sh" > "$tmp/driver-no-pane.sh"
missing="$(whole_set "$tmp/driver-no-pane.sh")"
[ "$missing" = " k2_pane_build_for_embed" ] && pass "refused: the distributor driver without its pane build" || fail "the driver without its pane build is not refused" "missing: [$missing]"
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
