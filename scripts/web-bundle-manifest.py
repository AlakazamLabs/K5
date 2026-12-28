#!/usr/bin/env python3
"""web-bundle-manifest.py: the relays' web-client manifest, release side.

The relays (k2-connect PR #86, k2-app-edge-bundle-sync) serve a brand's web
client from a tree laid out as loader/<name> + app/<version>/..., listed in a
manifest the release signer (k2sign, U2) signs as web-bundle-manifest-<brand>.json.
Run with python3 -I. Stdlib only.

  web-bundle-manifest.py loader <repo> <branded> <tree>
      write <tree>/loader/: <branded>/index.html with loader.js inlined (the
      edge serves loader/index.html alone) and the tab icons. <branded> is what
      `brand-values.mjs web-loader --out <branded>` wrote for the brand, so the
      product's name is the brand pack's. publish-web-bundles.sh uses it too.
  web-bundle-manifest.py make <tree> --brand B --serial N --release R
      print the manifest bytes for <tree>, in the relay's make-manifest form
      (json.dumps(indent=1, sort_keys=True) + newline). Sign them as they are.
      The tree must hold app/R/current.json ({version: R, protocol: n}, which
      the web build writes): the relays point /app/current.json at the
      release's own. No app/current.json here: the signer takes only files of
      a version's folder and the loader's.
  web-bundle-manifest.py serial <x.y.z>
      the serial a release's manifest carries: major*10^10 + minor*10^5 + patch,
      so it only goes up with the version (k2sign refuses one at or below the
      brand's last; release versions only go up too).

The rules are the ones k2sign checks before it signs (k2sign.py
web_manifest_evidence) and the relay checks before it serves.
"""

import hashlib
import json
import os
import re
import shutil
import sys

SCHEMA = "k2-web-bundle/1"
BRANDS = ("k2", "k5", "k5-preview")
SEGMENT_RE = re.compile(r"^[A-Za-z0-9_~@+=,-][A-Za-z0-9._~@+=,-]{0,254}$")
VERDIR_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._+-]{0,63}$")
VERSION_RE = re.compile(r"^(0|[1-9][0-9]{0,5})\.(0|[1-9][0-9]{0,5})\.(0|[1-9][0-9]{0,5})$")
MAX_FILES = 20000
MAX_FILE_BYTES = 64 << 20
MAX_TOTAL_BYTES = 1 << 30
SERIAL_MAX = 10 ** 12


def die(msg):
    sys.stderr.write("web-bundle-manifest: %s\n" % msg)
    sys.exit(1)


def serial_of(version):
    m = VERSION_RE.match(version)
    if not m:
        die("bad version %r (x.y.z)" % version)
    a, b, c = (int(x) for x in m.groups())
    if a >= 100 or b >= 10 ** 5 or c >= 10 ** 5:
        die("version %s does not fit the serial scheme (major < 100, minor and patch < 100000)" % version)
    s = a * 10 ** 10 + b * 10 ** 5 + c
    if not 1 <= s <= SERIAL_MAX:
        die("version %s gives serial %d, outside 1..%d" % (version, s, SERIAL_MAX))
    return s


def loader(repo, branded, tree):
    src = os.path.join(repo, "web", "loader")
    html = open(os.path.join(branded, "index.html"), encoding="utf-8").read()
    js = open(os.path.join(branded, "loader.js"), encoding="utf-8").read()
    if "</script>" in js.lower():
        die("loader.js contains </script>: cannot inline it")
    m = re.search(r'<script\s+src=["\']/loader\.js["\'][^>]*>\s*</script>', html)
    if not m:
        die('no <script src="/loader.js"> in the loader page')
    html = html[:m.start()] + "<script>\n%s\n</script>" % js + html[m.end():]
    out = os.path.join(tree, "loader")
    os.makedirs(out, exist_ok=True)
    with open(os.path.join(out, "index.html"), "w", encoding="utf-8") as f:
        f.write(html)
    # The brand's own tab icons, which web-loader wrote beside the page; else ours.
    icons = sorted(n for n in os.listdir(branded) if n not in ("index.html", "loader.js"))
    for name in icons:
        shutil.copy2(os.path.join(branded, name), os.path.join(out, name))
    for name in () if icons else ("favicon.ico", "favicon-32.png"):
        p = os.path.join(src, name)
        if os.path.isfile(p):
            shutil.copy2(p, os.path.join(out, name))
        elif name == "favicon.ico":
            die("missing web/loader/favicon.ico")


def check_current(tree, release):
    """app/<release>/current.json: what the relays point /app/current.json at."""
    rel = "app/%s/current.json" % release
    try:
        with open(os.path.join(tree, rel), encoding="utf-8") as f:
            cur = json.load(f)
    except (OSError, ValueError) as e:
        die("%s: %s" % (rel, e))
    p = cur.get("protocol") if isinstance(cur, dict) else None
    if not isinstance(p, int) or isinstance(p, bool) or p < 1 or cur != {"version": release, "protocol": p}:
        die('%s must be {"version": "%s", "protocol": <n>} (it is %s)' % (rel, release, json.dumps(cur)[:200]))


def make(tree, brand, serial, release):
    if brand not in BRANDS:
        die("brand %r is not one we build (%s)" % (brand, ", ".join(BRANDS)))
    if not VERSION_RE.match(release):
        die("bad release %r (x.y.z)" % release)
    if not 1 <= serial <= SERIAL_MAX:
        die("serial must be 1..%d" % SERIAL_MAX)
    tops = sorted(os.listdir(tree))
    if tops != ["app", "loader"]:
        die("%s must hold exactly app/ and loader/ (it holds %s)" % (tree, ", ".join(tops)))
    entries, total = [], 0
    for top in ("loader", "app"):
        for dirpath, dirs, files in os.walk(os.path.join(tree, top)):
            dirs.sort()
            for d in dirs:
                if os.path.islink(os.path.join(dirpath, d)):
                    die("a symlink in the tree: %s" % os.path.join(dirpath, d))
            for name in sorted(files):
                full = os.path.join(dirpath, name)
                if os.path.islink(full) or not os.path.isfile(full):
                    die("not a plain file: %s" % full)
                rel = os.path.relpath(full, tree).replace(os.sep, "/")
                segs = rel.split("/")
                if not all(SEGMENT_RE.match(s) for s in segs):
                    die("a path the relays refuse: %s" % rel)
                if segs[0] == "loader" and len(segs) != 2:
                    die("loader files must be loader/<name>: %s" % rel)
                if segs[0] == "app" and (len(segs) < 3 or not VERDIR_RE.match(segs[1])):
                    die("app files must be app/<version>/...: %s" % rel)
                h = hashlib.sha256()
                with open(full, "rb") as f:
                    for chunk in iter(lambda: f.read(1 << 16), b""):
                        h.update(chunk)
                size = os.path.getsize(full)
                if size > MAX_FILE_BYTES:
                    die("%s is over %d bytes" % (rel, MAX_FILE_BYTES))
                total += size
                entries.append({"path": rel, "sha256": h.hexdigest(), "size": size})
    if not any(e["path"] == "loader/index.html" for e in entries):
        die("no loader/index.html in %s" % tree)
    if not any(e["path"].startswith("app/") for e in entries):
        die("no app/<version>/ files in %s" % tree)
    check_current(tree, release)
    if len(entries) > MAX_FILES or total > MAX_TOTAL_BYTES:
        die("%d files, %d bytes: over the relays' limits" % (len(entries), total))
    m = {"schema": SCHEMA, "brand": brand, "serial": serial, "release": release, "files": entries}
    return (json.dumps(m, indent=1, sort_keys=True) + "\n").encode()


def main(argv):
    if len(argv) >= 2 and argv[1] == "serial" and len(argv) == 3:
        print(serial_of(argv[2]))
        return 0
    if len(argv) == 5 and argv[1] == "loader":
        loader(argv[2], argv[3], argv[4])
        return 0
    if len(argv) == 9 and argv[1] == "make":
        opts = dict(zip(argv[3::2], argv[4::2]))
        if set(opts) != {"--brand", "--serial", "--release"} or not re.match(r"^[1-9][0-9]{0,12}$", opts["--serial"]):
            die("make <tree> --brand B --serial N --release R")
        sys.stdout.buffer.write(make(argv[2], opts["--brand"], int(opts["--serial"]), opts["--release"]))
        return 0
    die("usage: loader <repo> <branded> <tree> | make <tree> --brand B --serial N --release R | serial <x.y.z>")


if __name__ == "__main__":
    sys.exit(main(sys.argv))
