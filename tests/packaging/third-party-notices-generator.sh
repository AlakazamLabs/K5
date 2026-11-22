#!/usr/bin/env bash
# third-party-notices.sh — the third-party notices without cargo or the
# network: scripts/notices/notices.py on recorded-shape cargo-about JSON,
# and scripts/notices/third-party-notices.sh with stub cargo, cargo-about
# and curl. The real run is `scripts/notices/third-party-notices.sh ci`
# (scripts/ci/checks.sh audit). No skips.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
PY="$ROOT/scripts/notices/notices.py"
SH="$ROOT/scripts/notices/third-party-notices.sh"

pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; echo "        ${2:-}" >&2; fail=$((fail + 1)); }

tmp="$(mktemp -d)"
# The exit status survives the clean-up. bash 3.2 hands this trap a 0
# after a set -u crash, so a run that stopped before its summary exits 1.
finished=0
trap 'rc=$?; rm -rf "$tmp"; [ "$rc" != 0 ] || [ "$finished" = 1 ] || rc=1; exit $rc' EXIT

echo "about.toml comes from deny.toml:"
rc=0; out="$(python3 "$PY" about-toml "$ROOT/deny.toml" "$tmp/about.toml" 2>&1)" || rc=$?
if [ "$rc" = 0 ]; then
    rc=0; out="$(python3 - "$ROOT/deny.toml" "$tmp/about.toml" <<'PY' 2>&1
import sys, tomllib
deny, about = (tomllib.load(open(p, "rb")) for p in sys.argv[1:])
errs = []
def want(c, w):
    if not c: errs.append(w)
want(sorted(about["accepted"]) == sorted(deny["licenses"]["allow"]), f"accepted = deny.toml's allow, got {about['accepted']}")
want(about["accepted"][0] == "Apache-2.0", f"the licences that need no copyright line come first, got {about['accepted'][:3]}")
want(about["targets"] == deny["graph"]["targets"], f"targets = deny.toml's graph targets, got {about['targets']}")
want(about["ignore-dev-dependencies"] is True, "dev-dependencies left out")
want(about["ignore-build-dependencies"] is False, "build-time dependencies kept (as cargo-deny)")
want(about["workarounds"] == [], "no workaround (each fetches from the network)")
want(about["private"] == {"ignore": True}, "K2's own unpublished crates skipped")
ex = {e["crate"]: e["allow"] for e in deny["licenses"]["exceptions"]}
got = {k: v["accepted"] for k, v in about.items() if isinstance(v, dict) and "accepted" in v}
want(got == ex, f"one table per recorded exception, got {got}")
for e in errs: print(e)
sys.exit(1 if errs else 0)
PY
)" || rc=$?
fi
[ "$rc" = 0 ] && pass "accepted, targets, exceptions and the dependency kinds as deny.toml says" || fail "about.toml" "$out"

printf '[licenses]\nallow = ["MIT"]\n' > "$tmp/deny-notargets.toml"
rc=0; out="$(python3 "$PY" about-toml "$tmp/deny-notargets.toml" "$tmp/x.toml" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"no [graph] targets"* ]] && pass "a deny.toml without targets is refused" || fail "no targets" "rc=$rc $out"

# ── A fixture tree: deny.toml, NOTICE.md, Cargo.lock and crate sources ──
fx="$tmp/tree"
# The brand build's MPL list (the MPL source gate needs it): a row for a crate no
# fixture graph holds, skipped; the MPL cases below write their own.
mpl_default() { mkdir -p "$fx/scripts/brand"; printf '# fixture\ncargo:no-such-crate@0.0.0\tMPL-2.0\tnot in any fixture graph\n' > "$fx/scripts/brand/mpl-files.tsv"; }
mpl_default
mkdir -p "$tmp/mpl" && cp "$ROOT"/tests/packaging/fixtures/notices-mpl/*.LICENSE* "$tmp/mpl/"
mkdir -p "$fx/reg"
cat > "$fx/deny.toml" <<'EOF'
[graph]
targets = ["x86_64-unknown-linux-gnu", "aarch64-apple-darwin"]
exclude-dev = true

[licenses]
allow = ["MIT", "Apache-2.0"]

[[licenses.exceptions]]
crate = "cssparser"
allow = ["MPL-2.0"]

[[licenses.exceptions]]
crate = "notify"
allow = ["CC0-1.0"]

[[licenses.exceptions]]
crate = "mplb"
allow = ["MPL-2.0"]
EOF
cat > "$fx/NOTICE.md" <<'EOF'
# NOTICE

**K2 by Alakazam Labs**, a fixture.
Copyright 2025-2026 Alakazam Labs.

## Third-party: some icons (MIT)

Glyphs for the file list.

## Third-party: Fixture Sans 1.0 (SIL Open Font License 1.1)

Fixture Sans, compiled into a renderer.

```
## not a heading inside a fence
```

## Third-party: Fixture Mono (Apache-2.0)

The terminal's bundled font, compiled in.

## Third-party: the last one (MIT)

Not one of those either.
EOF
printf 'version = 4\n' > "$fx/Cargo.lock"
mkdir -p "$fx/scripts/notices" "$fx/data"
printf 'Supplement file text.\n' > "$fx/data/sup.txt"
cat > "$fx/scripts/notices/supplement.md" <<'EOF'
# Supplement

## Licence texts no package ships

### A file

<!-- BEGIN FILE: data/sup.txt -->
~~~~text
Supplement file text.
~~~~
<!-- END FILE -->

### An MPL-2.0 file under its own copyright line

~~~~text
Copyright (c) 2020 The Grammar Authors

Mozilla Public License Version 2.0
==================================

1. Definitions
--------------

The fixture body.
~~~~

### A combined licence file, twice

~~~~text
Apache License
Version 2.0, January 2004

Mozilla Public License Version 2.0

1. Definitions

Either licence, at your option.
~~~~

~~~~text
Apache License
Version 2.0, January 2004

Mozilla Public License Version 2.0

1. Definitions

Either licence, at your option.
~~~~

### A text the list already prints

~~~~text
CC0 1.0 Universal
~~~~

### Public Suffix List (MPL-2.0)

The copy a release embeds, in K2's source tree at that release's tag:
`https://github.com/Alakazam-211/K2/blob/v1.2.3/crates/vault/data/public_suffix_list.dat`

<!-- BEGIN FILE lines=1-1: crates/vault/data/public_suffix_list.dat -->
~~~~text
// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0.
~~~~
<!-- END FILE -->

### A notice K2 wrote

<!-- BEGIN FILE: data/k2notice.txt -->
~~~~text
The price table is a trimmed copy. K2 uses it to show an estimate.
~~~~
<!-- END FILE -->

### K2's own widget library

<!-- BEGIN FILE: src/renderer/zen-lib/k2-png@1.0.1/LICENSE.txt -->
~~~~text
K2 help button (widget kit) 1.0.1 - licence texts. K2's own code (Alakazam Labs), under K2's licence.

MIT License

Copyright (c) 2025-2026 Alakazam Labs
~~~~
<!-- END FILE -->

## Earlier releases

Earlier K2 releases included a library; the offer stands.
EOF
printf '{"version": "1.2.3"}\n' > "$fx/package.json"
cp "$ROOT/LICENSE.md" "$fx/LICENSE.md"
mkdir -p "$fx/crates/vault/data" "$fx/crates/lastone"
printf '[package]\nname = "vault"\n' > "$fx/crates/vault/Cargo.toml"
printf '[package]\nname = "lastone"\n' > "$fx/crates/lastone/Cargo.toml"
printf '// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0.\n// VERSION: 2026-10-07_07-28-19_UTC\n// COMMIT: 3929462652695bad04f0a27afb600974014a3c8b\nexample.test\n' > "$fx/crates/vault/data/public_suffix_list.dat"
cat > "$fx/scripts/notices/sections.toml" <<'EOF'
[[section]]
file = "NOTICE.md"
heading = "## Third-party: some icons"
prefix = true
ships = ["app"]

[[section]]
file = "NOTICE.md"
heading = "## Third-party: Fixture Sans"
prefix = true
ships = ["all"]

[[section]]
file = "NOTICE.md"
heading = "## Third-party: Fixture Mono"
prefix = true
ships = ["all"]

[[section]]
file = "NOTICE.md"
heading = "## Third-party: the last one"
prefix = true
ships = ["crates/lastone"]

[[section]]
file = "scripts/notices/supplement.md"
heading = "## Licence texts no package ships"
ships = ["all"]

[[section]]
file = "scripts/notices/supplement.md"
heading = "### A file"
ships = ["all"]

[[section]]
file = "scripts/notices/supplement.md"
heading = "### An MPL-2.0 file"
prefix = true
ships = ["all"]

[[section]]
file = "scripts/notices/supplement.md"
heading = "### A combined licence file, twice"
ships = ["all"]

[[section]]
file = "scripts/notices/supplement.md"
heading = "### A text the list already prints"
ships = ["all"]

[[section]]
file = "scripts/notices/supplement.md"
heading = "### Public Suffix List"
prefix = true
ships = ["crates/vault"]
partner = "psl"

[[section]]
file = "scripts/notices/supplement.md"
heading = "### A notice K2 wrote"
ships = ["all"]
partner = "neutral"

[[section]]
file = "scripts/notices/supplement.md"
heading = "### K2's own widget library"
ships = ["all"]
partner = "zen-mit"

[[section]]
file = "scripts/notices/supplement.md"
heading = "## Earlier releases"
ships = ["public"]
EOF
# The Zen widget library: its manifest, one third-party library's licence
# file, and the daemon's embedded table (zen_lib_bundled.rs), which every
# list carries (the app's and the daemon's).
mkdir -p "$fx/src/shared" "$fx/src/renderer/zen-lib/three@0.186.0" "$fx/crates/k2-daemon/src"
printf 'The MIT License\n\nCopyright (c) three.js authors\n' > "$fx/src/renderer/zen-lib/three@0.186.0/LICENSE.txt"
printf '{"libs": [{"id": "three", "version": "0.186.0", "license": "MIT", "licenseFile": "LICENSE.txt", "source": "bundled", "copyright": "three.js authors"}, {"id": "k2-help", "version": "1.0.1", "license": "MIT", "licenseFile": "LICENSE.txt", "source": "bundled", "copyright": "Copyright (c) 2025-2026 Alakazam Labs"}, {"id": "later", "version": "2.0.0", "license": "MIT", "licenseFile": "LICENSE.txt", "source": "download", "copyright": "x"}]}\n' > "$fx/src/shared/zen-lib.json"
cat > "$fx/crates/k2-daemon/src/zen_lib_bundled.rs" <<'EOF'
pub static FILES: &[(&str, &str, &[u8])] = &[
    ("three@0.186.0", "three.js", include_bytes!("../../../src/renderer/zen-lib/three@0.186.0/three.js")),
    ("k2-help@1.0.1", "k2-help.js", include_bytes!("../../../src/renderer/zen-lib/k2-help@1.0.1/k2-help.js")),
];
EOF
mkcrate() { # name version [NOTICE text]
    local d="$fx/reg/$1-$2"
    mkdir -p "$d"
    printf '[package]\nname = "%s"\nversion = "%s"\n' "$1" "$2" > "$d/Cargo.toml"
    printf 'license text\n' > "$d/LICENSE"
    if [ $# -ge 3 ]; then printf '%s\n' "$3" > "$d/NOTICE"; fi
}
mkbare() { # name version: a package that ships no licence file
    mkdir -p "$fx/reg/$1-$2/src"
    printf '[package]\nname = "%s"\nversion = "%s"\n' "$1" "$2" > "$fx/reg/$1-$2/Cargo.toml"
    printf '// not a licence\n' > "$fx/reg/$1-$2/src/license.rs"
}
mkcrate alpha 1.0.0
mkdir -p "$fx/reg/alpha-1.0.0/third_party/clib" "$fx/reg/alpha-1.0.0/src"
printf 'Copyright 1998 The C Library Authors\nRedistribution notice for the bundled C code.\n' > "$fx/reg/alpha-1.0.0/third_party/clib/COPYING"
printf '// code, not a licence\n' > "$fx/reg/alpha-1.0.0/src/license.rs"
mkcrate beta 2.1.0 "Beta
Copyright 2024 The Beta Authors"
mkcrate cssparser 0.29.6
printf '{"git": {"sha1": "fedcba9876543210fedcba9876543210fedcba98"}, "path_in_vcs": ""}\n' > "$fx/reg/cssparser-0.29.6/.cargo_vcs_info.json"
mkcrate notify 7.0.0
mkcrate mplb 1.0.0
mkbare gamma 0.3.0
mkbare dual 1.2.0
mkbare delta 0.0.9
mkbare eps 0.1.0
# An untaken option: an Apache-2.0 OR GPL-2.0-only crate listed under Apache-2.0
# ships a GPL text that must stay out.
mkcrate selfc 1.3.0
printf 'GNU GENERAL PUBLIC LICENSE\nVersion 2, June 1991\n' > "$fx/reg/selfc-1.3.0/LICENSE-GPLv2"
# A -sys crate's bundled parts, by bundled.toml.
mkcrate foo-sys 0.1.0
mkdir -p "$fx/reg/foo-sys-0.1.0/vendor/c" "$fx/reg/foo-sys-0.1.0/lib"
printf 'C library licence, part pending\n' > "$fx/reg/foo-sys-0.1.0/vendor/c/COPYING"
printf 'Compiled part licence\n' > "$fx/reg/foo-sys-0.1.0/lib/LICENSE"
printf '/*\n * Copyright (c) 1999 The Header Authors\n * Use it as you like, keeping this line.\n */\nint z;\n' > "$fx/reg/foo-sys-0.1.0/lib/z.h"
hsum="$(printf 'Copyright (c) 1999 The Header Authors\nUse it as you like, keeping this line.\n' | python3 -c 'import hashlib,sys;print(hashlib.sha256(sys.stdin.buffer.read()).hexdigest())')"
mkcrate bar-sys 0.2.0
mkdir -p "$fx/reg/bar-sys-0.2.0/sub"
printf 'Uncovered part licence\n' > "$fx/reg/bar-sys-0.2.0/sub/LICENSE"
mkdir -p "$fx/scripts/notices"
cat > "$fx/scripts/notices/bundled.toml" <<'EOF'
[[part]]
crate = "foo-sys"
part = "c"
paths = ["vendor/c/"]
status = "pending"

[[part]]
crate = "foo-sys"
part = "lib"
paths = ["lib/"]
status = "compiled"
targets = ["x86_64-unknown-linux-gnu"]
builds = "public"
builds_note = "a test ruling"
signed_off = "a test sign-off"
excerpts = [{ file = "lib/z.h", start = "Copyright (c) 1999", end = "keeping this line.", title = "the header's notice", sha256 = "HSUM" }]
EOF
sed -i.bak "s/HSUM/$hsum/" "$fx/scripts/notices/bundled.toml" && rm -f "$fx/scripts/notices/bundled.toml.bak"
mkdir -p "$fx/brand/k2" "$fx/brand/xy" "$fx/brand/k5"
printf 'id = "k5"\n\n[names]\nproduct = "K5"\n' > "$fx/brand/k5/brand.toml"
mkdir -p "$fx/brand/k5-preview" && printf 'id = "k5-preview"\n\n[names]\nproduct = "K5 Preview"\n' > "$fx/brand/k5-preview/brand.toml"
printf 'id = "k2"\n\n[zones]\nlabel = "k2.example"\n\n[control]\nconnect = "https://connect.k2.example"\nrelay = "relay.k2.example"\n\n[feeds]\ndownloads = "https://github.com/Alakazam-211/K2/releases/download"\n' > "$fx/brand/k2/brand.toml"
printf 'id = "xy"\n\n[names]\nproduct = "Fixture Desk"\n' > "$fx/brand/xy/brand.toml"
# The bundled-code gate's input: alpha compiles a C file with cc.
printf 'int x;\n' > "$fx/reg/alpha-1.0.0/third_party/clib/x.c"
cat > "$fx/metadata.json" <<'EOF'
{"packages": [{"name": "alpha", "version": "1.0.0", "id": "alpha-id"}, {"name": "foo-sys", "version": "0.1.0", "id": "foo-id"}],
 "resolve": {"nodes": [{"id": "alpha-id", "deps": [{"name": "cc", "dep_kinds": [{"kind": "build"}]}]},
                       {"id": "foo-id", "deps": [{"name": "cc", "dep_kinds": [{"kind": "build", "target": null}]}]}]}}
EOF
printf 'int y;\n' > "$fx/reg/foo-sys-0.1.0/lib/y.c"
# Decoding: a Latin-1 file with a form feed.
printf 'Caf\xe9 notice\n\x0c\nPage two\n' > "$fx/reg/alpha-1.0.0/NOTICE.latin"
mkdir -p "$fx/vendor/kit/crates/vend"
printf '[package]\nname = "vend"\nversion = "0.18.1"\n' > "$fx/vendor/kit/crates/vend/Cargo.toml"
printf 'MIT License\n\nCopyright (c) 2026 The Kit Team\n' > "$fx/vendor/kit/LICENSE-MIT"
# The checked-in upstream files: gamma's LICENSE, and delta's look that
# found none.
mkdir -p "$fx/clarify/gamma@0.3.0" "$fx/clarify/delta@0.0.9"
printf 'MIT License\n\nCopyright (c) 2019 Gamma Upstream\n' > "$fx/clarify/gamma@0.3.0/LICENSE"
gsum="$(python3 -c 'import hashlib,sys;print(hashlib.sha256(open(sys.argv[1],"rb").read()).hexdigest())' "$fx/clarify/gamma@0.3.0/LICENSE")"
cat > "$fx/clarify/gamma@0.3.0/SOURCE.toml" <<EOF
crate = "gamma"
version = "0.3.0"
repository = "https://example.test/gamma.git"
commit = "0123456789abcdef0123456789abcdef01234567"
commit_from = "the package's .cargo_vcs_info.json"
path_in_vcs = ""
looked_in = ["/"]
note = "no NOTICE file upstream at 0123456789ab (checked)"

[[file]]
upstream_path = "LICENSE"
stored = "LICENSE"
sha256 = "$gsum"
EOF
cat > "$fx/clarify/delta@0.0.9/SOURCE.toml" <<'EOF'
crate = "delta"
version = "0.0.9"
repository = "https://example.test/delta.git"
commit = "89abcdef0123456789abcdef0123456789abcdef"
commit_from = "the tag v0.0.9"
path_in_vcs = ""
looked_in = ["/"]
note = "no licence, copyright or NOTICE file upstream at 89abcdef0123 (checked)"
EOF

# run <out.json> <crate spec>...: a cargo-about JSON in its real shape. A
# crate spec is name:version:expr:licence id[,id]; texts are shared by id.
# The bare crates (no licence file) get cargo-about's standard text.
run() {
    local out="$1"; shift
    python3 - "$fx" "$out" "$@" <<'PY'
import json, sys
fx, out, specs = sys.argv[1], sys.argv[2], sys.argv[3:]
TEXT = {
    "MIT": ("MIT License", "MIT License\r\n\r\nCopyright (c) 2024 The Fixture Authors <b>bold</b>\x1b[31m\r\n\r\nPermission is hereby granted...   \r\n"),
    "Apache-2.0": ("Apache License 2.0", "Apache License\nVersion 2.0, January 2004\n"),
    "MPL-2.0": ("Mozilla Public License 2.0", "Mozilla Public License Version 2.0\n==================================\n\n1. Definitions\n--------------\n\nThe fixture body.\n"),
    # The same text, its white space and rules laid out another way.
    "MPLWS": ("Mozilla Public License 2.0", "Mozilla Public License Version 2.0\n=====\n\n1.  Definitions\n---\n\nThe   fixture\nbody.\n"),
    "CC0-1.0": ("Creative Commons Zero v1.0 Universal", "CC0 1.0 Universal\n"),
    "GPL-3.0-only": ("GNU General Public License v3.0 only", "GNU GENERAL PUBLIC LICENSE\n"),
    "END": ("Bad", "a\nEND OF THIRD-PARTY NOTICES\nb\n"),
    # The real MPL-2.0 copies (tests/packaging/fixtures/notices-mpl): http and https in Exhibit A.
    "MPLDT": ("Mozilla Public License 2.0", open(f"{fx}/../mpl/dtoa-short-0.3.5.LICENSE").read()),
    "MPLOE": ("Mozilla Public License 2.0", open(f"{fx}/../mpl/option-ext-0.2.0.LICENSE.txt").read()),
    "FFFD": ("Bad", "a decoded \ufffd wrongly\n"),
    # A licence's own words, which stay as they are: the internal-words
    # rule reads only our own lines.
    "WORDS": ("Words License", "Words License\n\nNew versions may be published.\n17. Interpretation of\nSections 15 and 16. A pending ruling, signed off by\nthe author, card #9, author@example.test.\n"),
}
BARE = {"gamma", "dual", "delta", "vend", "eps"}
def pkg(name, ver, expr):
    d = f"{fx}/vendor/kit/crates/vend" if name == "vend" else f"{fx}/reg/{name}-{ver}"
    return {"name": name, "version": ver, "id": f"registry+https://github.com/rust-lang/crates.io-index#{name}@{ver}",
            "license": expr, "source": None if name == "vend" else "registry+https://github.com/rust-lang/crates.io-index",
            "manifest_path": f"{d}/Cargo.toml", "repository": {"beta": "https://example.test/beta", "cssparser": "https://example.test/rust-cssparser", "gamma": "https://github.com/Alakazam-211/gamma"}.get(name),
            "authors": ["Delta Dev <d@example.test>"] if name == "delta" else [], "publish": None}
licenses, crates = {}, []
for s in specs:
    name, ver, expr, ids = s.split(":")
    p = pkg(name, ver, expr)
    crates.append({"package": p, "license": expr})
    for i in [x for x in ids.split(",") if x]:
        lid = "MIT" if i in ("END", "FFFD", "WORDS") else "MPL-2.0" if i in ("MPLWS", "MPLDT", "MPLOE") else i
        full, text = TEXT[i]
        src = f"{fx}/reg/{name}-{ver}/LICENSE"
        if name in BARE:  # no licence file: cargo-about's standard text
            src, text = None, (f"{full}\n\nCopyright (c) <year> <copyright holders>\n\nThe standard text.\n" if lid == "MIT"
                               else f"{full}\n\nThe standard text.\n")
        lic = licenses.setdefault((lid, text), {"name": full, "id": lid, "first_of_kind": False, "text": text,
                                                 "source_path": src, "used_by": []})
        lic["used_by"].append({"crate": p, "path": None})
json.dump({"overview": [], "licenses": list(licenses.values()), "crates": crates}, open(out, "w"))
PY
}

merge() { # <out> <name=json>...
    local out="$1"; shift
    python3 "$PY" merge --root "$fx" --about-version 0.9.3 --out "$out" --report "$out.report" --clarify "$fx/clarify" "$@"
}

echo "merge, render, the shipped files and the rules for crates that ship none:"
run "$tmp/a.json" alpha:1.0.0:MIT:MIT beta:2.1.0:"MIT OR Apache-2.0":Apache-2.0 cssparser:0.29.6:MPL-2.0:MPL-2.0 \
    gamma:0.3.0:MIT:MIT dual:1.2.0:"MIT OR Apache-2.0":Apache-2.0 selfc:1.3.0:"Apache-2.0 OR GPL-2.0-only":Apache-2.0 \
    foo-sys:0.1.0:MIT:MIT
run "$tmp/b.json" alpha:1.0.0:MIT:MIT notify:7.0.0:CC0-1.0:CC0-1.0 delta:0.0.9:MIT:MIT vend:0.18.1:"MIT OR Apache-2.0":MIT
rc=0; out="$(merge "$tmp/list.txt" prog-a="$tmp/a.json" prog-b="$tmp/b.json" 2>&1)" || rc=$?
[ "$rc" = 0 ] && pass "two runs merge" || fail "merge" "rc=$rc $out"
list="$(cat "$tmp/list.txt" 2>/dev/null || true)"
report="$(cat "$tmp/list.txt.report" 2>/dev/null || true)"
[ "$(head -1 "$tmp/list.txt")" = "THIRD-PARTY NOTICES" ] && [ "$(tail -1 "$tmp/list.txt")" = "END OF THIRD-PARTY NOTICES" ] \
    && pass "the head and end lines" || fail "head/end" "$(head -1 "$tmp/list.txt") ... $(tail -1 "$tmp/list.txt")"
[ "$(grep -c '^alpha 1.0.0  MIT  https://crates.io/crates/alpha/1.0.0$' "$tmp/list.txt")" = 1 ] \
    && pass "a crate in both runs is listed once, with its crates.io link" || fail "alpha once" "$list"
grep -q '^beta 2.1.0  MIT OR Apache-2.0  https://example.test/beta$' "$tmp/list.txt" \
    && pass "a crate's repository is its link" || fail "beta link" "$list"
[[ "$list" == *"prog-a, prog-b"* ]] && pass "the programs are named" || fail "programs" "$list"
[[ "$list" == *"From beta 2.1.0: NOTICE"*"Copyright 2024 The Beta Authors"* ]] \
    && pass "a crate's NOTICE file is in verbatim" || fail "NOTICE" "$list"
grep -q 'NOTICE picked up: beta 2.1.0 (MIT OR Apache-2.0): NOTICE' <<<"$out" \
    && pass "the NOTICE pick-up is reported" || fail "NOTICE report" "$out"
[[ "$list" == *"From alpha 1.0.0: third_party/clib/COPYING"*"Copyright 1998 The C Library Authors"* ]] \
    && pass "a licence file deep in a package (bundled C code) is in verbatim" || fail "nested COPYING" "$list"
[[ "$list" != *"not a licence"* && "$list" != *"code, not a licence"* ]] \
    && pass "a source file named after the word (src/license.rs) is not taken" || fail "license.rs" "$list"
[ "$(grep -c '^Text from alpha 1.0.0: LICENSE$' "$tmp/list.txt")" = 1 ] \
    && pass "a licence text cargo-about already took is not repeated in section 3" || fail "dedupe" "$list"
[[ "$list" == *"Copyright (c) 2024 The Fixture Authors <b>bold</b>"* ]] \
    && pass "a crate's copyright line is kept, markup as plain text" || fail "copyright" "$list"
if LC_ALL=C grep -q $'\x1b\|\r' "$tmp/list.txt"; then fail "control characters" "an escape or CR survived"; else pass "no escape sequence or CR survives"; fi
grep -q '   $' "$tmp/list.txt" && fail "trailing spaces" "a line ends in spaces" || pass "no trailing spaces"
[[ "$list" == *"gamma 0.3.0  MIT"*"licence files from https://example.test/gamma.git at 0123456789abcdef0123456789abcdef01234567"* ]] \
    && [[ "$list" == *"gamma 0.3.0: LICENSE, from https://example.test/gamma.git at 0123456789abcdef"*"Copyright (c) 2019 Gamma Upstream"* ]] \
    && pass "rule 1/2: a single-licence crate that ships none gets its checked-in upstream file, commit recorded" || fail "upstream" "$list"
[[ "$list" == *"gamma 0.3.0: no NOTICE file upstream at 0123456789ab (checked)"* ]] \
    && pass "a checked upstream with no NOTICE says so" || fail "no NOTICE note" "$list"
[[ "$list" == *"dual 1.2.0  MIT OR Apache-2.0"*"listed under Apache-2.0: the package ships no licence file of its own"* ]] \
    && pass "rule 2: a dual-licensed crate that ships none is listed under its Apache-2.0 option" || fail "option" "$list"
[[ "$list" == *"Copyright (c) the delta authors (Delta Dev <d@example.test>)"* ]] \
    && pass "rule 2: with no file upstream either, the Cargo authors' line" || fail "authors" "$list"
grep -q '"delta 0.0.9 (MIT): Delta Dev <d@example.test>"' <<<"$report" \
    && pass "the report lists the authors-only crates" || fail "authors report" "$report"
[[ "$list" == *"vend 0.18.1"*"licence files from vendor/kit/ in the source tree"* ]] && [[ "$list" == *"From vend 0.18.1: vendor/kit/LICENSE-MIT (in the source tree)"*"Copyright (c) 2026 The Kit Team"* ]] \
    && pass "rule 2: a vendored path crate takes the licence files of the folder above it" || fail "vendor root" "$list"
grep -q '"gamma 0.3.0"' <<<"$report" && grep -q '"standard_text_only_before_the_rules"' <<<"$report" \
    && pass "the report lists the crates that shipped no file" || fail "report" "$report"
[[ "$list" == *"Crates under MPL-2.0, accepted by a recorded exception (deny.toml), unmodified:"*"is that published source, at the crates.io page below"*$'\n  cssparser 0.29.6  MPL-2.0\n    Source Code Form: https://crates.io/crates/cssparser/0.29.6\n    Upstream repository: https://example.test/rust-cssparser (published from commit fedcba9876543210fedcba9876543210fedcba98)\n    cssparser 0.29.6 is used unmodified.\n'* ]] \
    && pass "rule 1: each MPL-2.0 crate with its exact version, its crates.io Source Code Form, its repository and commit, and unmodified" || fail "MPL" "$list"
[[ "$list" == *"From foo-sys 0.1.0: lib/z.h (the header's notice)"*$'\n\nCopyright (c) 1999 The Header Authors\nUse it as you like, keeping this line.\n'* ]] \
    && pass "an excerpt of a compiled part's header goes in, its comment marks off" || fail "excerpt" "$list"
[[ "$list" == *"Crates under CC0-1.0, accepted by a recorded exception"*"notify 7.0.0"* ]] \
    && pass "the CC0-1.0 exception names its crates" || fail "CC0" "$list"
python3 - "$tmp/list.txt" "$fx/NOTICE.md" <<'PYN' && pass "NOTICE.md whole, as it is, in section 7, then the supplement in section 8" || fail "NOTICE.md and the supplement" "$list"
import sys
lst, notice = (open(p).read() for p in sys.argv[1:])
i = lst.index("7. NOTICE.md: the project's own notices, as they are")
j = lst.index("8. The notices no package's own files supply, as they are")
assert i < j < lst.index("END OF THIRD-PARTY NOTICES")
assert notice.rstrip("\n") in lst[i:j], "NOTICE.md is not there as it is"
assert "<!-- BEGIN FILE: data/sup.txt -->\n~~~~text\nSupplement file text.\n~~~~\n<!-- END FILE -->" in lst[j:]
PYN
[[ "$list" != *"THIRD-PARTY-NOTICES-PLACEHOLDER"* ]] && pass "no placeholder marker" || fail "marker" "$list"
[[ "$list" != *"GNU GENERAL PUBLIC LICENSE"* ]] \
    && grep -q '"selfc 1.3.0 (Apache-2.0 OR GPL-2.0-only): LICENSE-GPLv2 left out (GPL; listed under Apache-2.0)"' <<<"$report" \
    && pass "rule 1: a file of an OR option not taken (self_cell's GPL text) stays out, and the report says so" || fail "untaken option" "$report"
[[ "$list" == *"Compiled part licence"* && "$list" != *"C library licence, part pending"* ]] \
    && grep -q '"foo-sys 0.1.0: vendor/c/COPYING left out (part c: pending a licence ruling)"' <<<"$report" \
    && grep -q '"foo-sys 0.1.0: lib/LICENSE in (part lib, compiled on x86_64-unknown-linux-gnu)"' <<<"$report" \
    && pass "rule 2: a -sys crate's bundled part goes in only when bundled.toml says it is compiled on a release target" || fail "sys parts" "$report"
[[ "$list" == *"Café notice"$'\n\f\n'"Page two"* ]] && [[ "$list" != *$'\uFFFD'* ]] \
    && pass "a Latin-1 file is read as Latin-1 and a form feed stays; no U+FFFD in the list" || fail "decoding" "$(grep -n 'notice' "$tmp/list.txt" | head)"
rc=0; out="$(merge "$tmp/bc.txt" --metadata "$fx/metadata.json" prog-a="$tmp/a.json" prog-b="$tmp/b.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"alpha 1.0.0 compiles 1 native source file(s) (cc), and has no row signed off"* ]] && [[ "$out" != *"foo-sys 0.1.0 compiles"*"no row signed off"* ]] && [ ! -e "$tmp/bc.txt" ] \
    && pass "the bundled-code gate refuses a crate that compiles C with no signed-off row, and passes a signed one" || fail "bundled gate" "rc=$rc $out"
rc=0; out="$(K2_NOTICES_ALLOW_UNSIGNED_BUNDLED=1 merge "$tmp/bc.txt" --metadata "$fx/metadata.json" prog-a="$tmp/a.json" prog-b="$tmp/b.json" 2>&1)" || rc=$?
[ "$rc" = 0 ] && grep -q '"alpha 1.0.0: compiles 1 native source file(s) (cc): NO ROW SIGNED OFF"' "$tmp/bc.txt.report" \
    && pass "with the allowance it is written, and the report names the crate" || fail "bundled allow" "rc=$rc $out"
rc=0; out="$(K2_BRAND_DIR=brand/xy merge "$tmp/px.txt" --source-contact "source@desk.example.invalid" prog-a="$tmp/a.json" prog-b="$tmp/b.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"foo-sys 0.1.0: its lib is for public builds only (a test ruling), and this is a xy build"* ]] \
    && pass "a partner build that compiles a public-builds-only part (libgit2's rule) is refused" || fail "partner" "rc=$rc $out"
merge "$tmp/list2.txt" prog-a="$tmp/a.json" prog-b="$tmp/b.json" >/dev/null 2>&1
cmp -s "$tmp/list.txt" "$tmp/list2.txt" && pass "the same input gives the same bytes" || fail "determinism" "the two lists differ"
merge "$tmp/list3.txt" prog-b="$tmp/b.json" prog-a="$tmp/a.json" >/dev/null 2>&1
[ "$(sed 1,20d "$tmp/list.txt")" = "$(sed 1,20d "$tmp/list3.txt")" ] && pass "the run order changes only the programs line" || fail "order" "$(diff "$tmp/list.txt" "$tmp/list3.txt" | head)"

echo "the gate:"
refused() { # name want run-spec...
    local name="$1" want="$2" rc=0 out; shift 2
    run "$tmp/bad.json" "$@" foo-sys:0.1.0:MIT:MIT
    out="$(merge "$tmp/bad.txt" bad="$tmp/bad.json" 2>&1)" || rc=$?
    [ "$rc" = 1 ] && [[ "$out" == *"$want"* ]] && [ ! -e "$tmp/bad.txt" ] && pass "$name refused, nothing written" || fail "$name" "rc=$rc $out"
    rm -f "$tmp/bad.txt"
}
refused "no licence expression" "alpha 1.0.0: no licence expression" alpha:1.0.0:Unknown:
refused "no licence text" "alpha 1.0.0 (MIT): no licence text covers it" alpha:1.0.0:MIT:
refused "a licence off the allowlist" "alpha 1.0.0: GPL-3.0-only is not on deny.toml's allowlist" alpha:1.0.0:GPL-3.0-only:GPL-3.0-only
refused "MPL-2.0 on a crate with no exception" "alpha 1.0.0: MPL-2.0 is not on deny.toml's allowlist nor a recorded exception" alpha:1.0.0:MPL-2.0:MPL-2.0
refused "CC0-1.0 on another crate's exception" "beta 2.1.0: CC0-1.0 is not" beta:2.1.0:CC0-1.0:CC0-1.0
refused "a text with the list's end line in it" "has a line that is only 'END OF THIRD-PARTY NOTICES'" alpha:1.0.0:MIT:END
# A list for part of the programs (-p): another program's bundled rows are
# left out and named in the report; a whole list still refuses a stale row.
rc=0; out="$(merge "$tmp/pb.txt" prog-b="$tmp/b.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"bundled.toml names foo-sys, which no shipped program has: remove its rows"* ]] \
    && pass "a whole list refuses a bundled.toml row no program has" || fail "stale row" "rc=$rc $out"
rc=0; out="$(merge "$tmp/pb.txt" --partial yes prog-b="$tmp/b.json" 2>&1)" || rc=$?
[ "$rc" = 0 ] && grep -q '"foo-sys: lib' "$tmp/pb.txt.report" 2>/dev/null \
    && pass "a list for part of the programs leaves another program's bundled rows out, named in its report" || fail "partial rows" "rc=$rc $out $(grep -A3 bundled_rows "$tmp/pb.txt.report" 2>/dev/null)"
rm -f "$tmp/pb.txt" "$tmp/pb.txt.report"
refused "a -sys crate's bundled licence file no bundled.toml part covers" "bar-sys 0.2.0: sub/LICENSE is bundled code no part of scripts/notices/bundled.toml covers" bar-sys:0.2.0:MIT:MIT
refused "a text with a U+FFFD in it" "has a U+FFFD replacement character" alpha:1.0.0:MIT:FFFD
refused "a crate that ships no licence file and has no upstream one" "eps 0.1.0 (MIT): ships no licence file and has no checked-in upstream one" eps:0.1.0:MIT:MIT
rc=0; out="$(merge "$tmp/bad.txt" "$tmp/a.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"a run is <name>=<cargo-about.json>"* ]] && pass "a run without its name is refused" || fail "run name" "rc=$rc $out"
echo '{"licenses": []}' > "$tmp/nocrates.json"
rc=0; out="$(merge "$tmp/bad.txt" x="$tmp/nocrates.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"has no crates list"* ]] && pass "JSON that is not cargo-about's is refused" || fail "shape" "rc=$rc $out"
rm -rf "$fx/reg/beta-2.1.0.moved"; mv "$fx/reg/beta-2.1.0" "$fx/reg/beta-2.1.0.moved"
rc=0; out="$(merge "$tmp/bad.txt" prog-a="$tmp/a.json" 2>&1)" || rc=$?
mv "$fx/reg/beta-2.1.0.moved" "$fx/reg/beta-2.1.0"
[ "$rc" = 1 ] && [[ "$out" == *"beta 2.1.0: its source is not at"* ]] && pass "a crate whose source isn't fetched is refused" || fail "no source" "rc=$rc $out"

echo "one text once: the MPL-2.0 text alone once, each combined file once, identical files named:"
run "$tmp/r3.json" cssparser:0.29.6:MPL-2.0:MPL-2.0 mplb:1.0.0:MPL-2.0:MPLWS notify:7.0.0:CC0-1.0:CC0-1.0 foo-sys:0.1.0:MIT:MIT
rc=0; out="$(merge "$tmp/r3.txt" r3="$tmp/r3.json" 2>&1)" || rc=$?
r3="$(cat "$tmp/r3.txt" 2>/dev/null || true)"
[ "$rc" = 0 ] && python3 - "$tmp/r3.txt" <<'PYR' && pass "the MPL-2.0 text alone is printed once; both crates are named on it" || fail "MPL once" "rc=$rc $out $r3"
import sys
lines = open(sys.argv[1]).read().split("\n")
starts = [i for i, l in enumerate(lines) if l == "Mozilla Public License Version 2.0"]
alone = [i for i in starts if not any("Apache License" in l for l in lines[max(0, i - 5):i])]
assert len(starts) == 2 and len(alone) == 1, (starts, alone)
assert "Used by: cssparser 0.29.6, mplb 1.0.0" in lines
PYR
grep -q '"mpl_text_alone": 1' "$tmp/r3.txt.report" && grep -q '"combined_mpl_files": 1' "$tmp/r3.txt.report" \
    && pass "the report counts one MPL-2.0 text and one combined file" || fail "MPL report" "$(grep -n mpl "$tmp/r3.txt.report")"
has() { python3 -c 'import re,sys; n=lambda s: re.sub(r"\s+"," ",s); sys.exit(0 if n(sys.argv[2]) in n(open(sys.argv[1]).read()) else 1)' "$tmp/r3.txt" "$1"; }
has $'Copyright (c) 2020 The Grammar Authors\n\nThen the Mozilla Public License 2.0 text, printed once in this list: section 2, Mozilla Public License 2.0 (MPL-2.0).' \
    && [[ "$r3" == *$'Copyright (c) 2020 The Grammar Authors\n\nThen the Mozilla'* ]] \
    && pass "an MPL-2.0 file keeps its own copyright line and names the one copy of the text" || fail "MPL head" "$r3"
[ "$(grep -c '^Either licence, at your option.$' "$tmp/r3.txt")" = 1 ] \
    && has 'The same text as scripts/notices/supplement.md, under "A combined licence file, twice", above.' \
    && pass "a combined licence file stays whole, once; its second place names the first" || fail "combined once" "$r3"
has "The same text as section 2, Creative Commons Zero v1.0 Universal (CC0-1.0), above." \
    && pass "an identical text in the supplement names the one the list already prints" || fail "identical text" "$r3"
cp "$fx/scripts/notices/supplement.md" "$tmp/supplement.keep"
printf '\n#### Another MPL-2.0 text\n\n~~~~text\nMozilla Public License Version 2.0\n\n1. Definitions\n\nA body of its own.\n~~~~\n' >> "$fx/scripts/notices/supplement.md"
rc=0; out="$(merge "$tmp/bad.txt" r3="$tmp/r3.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"the list prints the MPL-2.0 text alone 2 times"* ]] && [ ! -e "$tmp/bad.txt" ] \
    && pass "a second, different MPL-2.0 text alone is refused" || fail "MPL twice" "rc=$rc $out"
cp "$tmp/supplement.keep" "$fx/scripts/notices/supplement.md"
printf '\n#### A pinned copy\n\n<!-- BEGIN FILE: data/sup.txt -->\n~~~~text\nApache License\nVersion 2.0, January 2004\n\nMozilla Public License Version 2.0\n\n1. Definitions\n\nEither licence, at your option.\n~~~~\n<!-- END FILE -->\n' >> "$fx/scripts/notices/supplement.md"
rc=0; out="$(merge "$tmp/bad.txt" r3="$tmp/r3.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"prints a combined licence file (MPL-2.0 with another licence) more than once"* ]] \
    && pass "a combined licence file printed twice is refused" || fail "combined twice" "rc=$rc $out"
cp "$tmp/supplement.keep" "$fx/scripts/notices/supplement.md"

echo "the real MPL-2.0 copies (compared on their terms, one canonical plain text):"
run "$tmp/r4.json" cssparser:0.29.6:MPL-2.0:MPLDT mplb:1.0.0:MPL-2.0:MPLOE foo-sys:0.1.0:MIT:MIT
cp "$fx/scripts/notices/supplement.md" "$tmp/supplement.keep3"
# The fixture's own MPL-2.0 block becomes a real copy under its copyright line.
# (The list then holds the MPL-2.0 first line twice: the one text alone, and
# the fixture's combined Apache-2.0 OR MPL-2.0 file.)
python3 - "$fx/scripts/notices/supplement.md" "$tmp/mpl/option-ext-0.2.0.LICENSE.txt" <<'PYR'
import re, sys
p, lic = sys.argv[1], open(sys.argv[2]).read()
s = open(p).read()
s2 = re.sub(r"(### An MPL-2.0 file under its own copyright line\n\n~~~~text\n).*?(~~~~\n)", lambda m: m.group(1) + "Copyright (c) 2020 The Grammar Authors\n\n" + lic + m.group(2), s, count=1, flags=re.S)
assert s2 != s
open(p, "w").write(s2)
PYR
{ printf '\n#### bird2'"'"'s licence, a markdown copy\n\n~~~~text\n'; cat "$ROOT/resources/notices/shiki-bird2-LICENSE"; printf '~~~~\n'; } >> "$fx/scripts/notices/supplement.md"
rc=0; out="$(merge "$tmp/r4.txt" r4="$tmp/r4.json" 2>&1)" || rc=$?
r4="$(cat "$tmp/r4.txt" 2>/dev/null || true)"
[ "$rc" = 0 ] && grep -q '"mpl_text_alone": 1' "$tmp/r4.txt.report" && [[ "$r4" == *"Used by: cssparser 0.29.6, mplb 1.0.0"* ]] \
    && [ "$(grep -c '^Mozilla Public License Version 2.0$' "$tmp/r4.txt")" = 2 ] && grep -q 'You can obtain one at http://mozilla.org/MPL/2.0/' "$tmp/r4.txt" \
    && python3 -c 'import re,sys; s=open(sys.argv[1]).read(); i=s.index("bird2"); assert "printed once in this list" in re.sub(r"\s+"," ",s[i:i+400])' "$tmp/r4.txt" \
    && pass "dtoa-short's (http), option-ext's (https) and shiki-bird2's markdown MPL-2.0 texts are one text: the plain one printed, both crates named, the markdown copy names it" \
    || fail "MPL real copies" "rc=$rc $out $(grep -n 'mpl_text_alone' "$tmp/r4.txt.report")"
python3 - "$fx/scripts/notices/supplement.md" "$tmp/mpl/dtoa-short-0.3.5.LICENSE" <<'PYW'
import sys
p, lic = sys.argv[1], open(sys.argv[2]).read()
assert "means Covered Software" in lic
changed = lic.replace("means Covered Software", "means Covered Code", 1)
open(p, "a").write("\n#### A copy with other words\n\n~~~~text\n" + changed + "~~~~\n")
PYW
rc=0; out="$(merge "$tmp/bad.txt" r4="$tmp/r4.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"the list prints the MPL-2.0 text alone 2 times"* ]] && [ ! -e "$tmp/bad.txt" ] \
    && pass "an MPL-2.0 copy whose terms differ in a word is not taken for the same text" || fail "MPL wording" "rc=$rc $out"
cp "$tmp/supplement.keep3" "$fx/scripts/notices/supplement.md"

echo "a list for the desktop app carries its JavaScript:"
rc=0; out="$(merge "$tmp/bad.txt" --app-program prog-a prog-a="$tmp/a.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"this list is for the desktop app (prog-a) but has no JavaScript half"* ]] && [ ! -e "$tmp/bad.txt" ] \
    && pass "a list whose programs include the app, made with no renderer module graphs, is refused" || fail "app no JS" "rc=$rc $out"
rc=0; out="$(merge "$tmp/srv.txt" --app-program k2 prog-a="$tmp/a.json" 2>&1)" || rc=$?
[ "$rc" = 0 ] && pass "a server list (the app not among its programs) needs no JavaScript half" || fail "server no JS" "rc=$rc $out"

echo "the excerpts' recorded texts, the MPL-2.0 source lines and the release tag:"
printf '/*\n * Copyright (c) 1999 The Header Authors\n * Use it freely, keeping this line.\n */\n' > "$fx/reg/foo-sys-0.1.0/lib/z.h"
rc=0; out="$(merge "$tmp/bad.txt" prog-a="$tmp/a.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"the text of bundled.toml's excerpt from lib/z.h (the header's notice) changed upstream (sha256 "*"bundled.toml records $hsum)"* ]] && [ ! -e "$tmp/bad.txt" ] \
    && pass "an excerpt whose text changed upstream stops the list until it is read again" || fail "excerpt sha" "rc=$rc $out"
printf '/*\n * Copyright (c) 1999 The Header Authors\n * Use it as you like, keeping this line.\n */\nint z;\n' > "$fx/reg/foo-sys-0.1.0/lib/z.h"
cp "$fx/scripts/notices/bundled.toml" "$tmp/bundled.toml.orig"
sed -i.bak 's/, sha256 = "[0-9a-f]*" }/ }/' "$fx/scripts/notices/bundled.toml"
rc=0; out="$(merge "$tmp/bad.txt" prog-a="$tmp/a.json" 2>&1)" || rc=$?
cp "$tmp/bundled.toml.orig" "$fx/scripts/notices/bundled.toml"
[ "$rc" = 1 ] && [[ "$out" == *"foo-sys lib: an excerpt without sha256"* ]] \
    && pass "an excerpt with no recorded sha256 is refused" || fail "excerpt no sha" "rc=$rc $out"

# The MPL sources (scripts/brand/mpl-files.tsv, when the tree has it) and the release tag.
cp "$fx/NOTICE.md" "$tmp/NOTICE.md.orig"
mkdir -p "$fx/scripts/brand" "$fx/data"
printf 'the list\n' > "$fx/data/list.dat"
notice_link() { # <line>: into the font section the list carries
    python3 - "$fx/NOTICE.md" "$1" <<'PY'
import sys
path, line = sys.argv[1], sys.argv[2]
s = open(path).read()
anchor = "The terminal's bundled font, compiled in.\n"
assert anchor in s
open(path, "w").write(s.replace(anchor, anchor + "\n" + line + "\n"))
PY
}
mpl_rows() { printf '# MPL rows\n'; printf '%s\n' "$@"; }
mpl_rows $'cargo:cssparser@0.29.6\tMPL-2.0\tthe parser' $'cargo:selectors@0.99.0\tMPL-2.0\tnot in this graph' \
    $'data/list.dat\tMPL-2.0\tthe list' $'npm:@scope/langs@4.0.2/dist/x.mjs\tMPL-2.0\tthe renderer' \
    $'third_party/dual/*\tMPL-2.0 OR Apache-2.0\ttaken under Apache-2.0' > "$fx/scripts/brand/mpl-files.tsv"
notice_link "The list: https://github.com/Alakazam-211/K2/blob/v1.2.3/data/list.dat"
rc=0; out="$(merge "$tmp/m.txt" prog-a="$tmp/a.json" 2>&1)" || rc=$?
[ "$rc" = 0 ] && grep -q '"cargo:selectors@0.99.0 (scripts/brand/mpl-files.tsv line 3): not in this graph"' "$tmp/m.txt.report" 2>/dev/null \
    && grep -q '"npm:@scope/langs@4.0.2/dist/x.mjs (scripts/brand/mpl-files.tsv line 5): the renderer is not in this list"' "$tmp/m.txt.report" \
    && pass "rule 5: each MPL-2.0 row this graph ships has its line; a crate or the renderer not in the graph is skipped and reported" || fail "rule 5 pass" "rc=$rc $out $(cat "$tmp/m.txt.report" 2>/dev/null | grep -A3 mpl_rows)"
gate_refused() { # name want
    local rc=0 out
    out="$(merge "$tmp/bad.txt" prog-a="$tmp/a.json" 2>&1)" || rc=$?
    [ "$rc" = 1 ] && [[ "$out" == *"notices MPL source gate: "*"$2"* ]] && [ ! -e "$tmp/bad.txt" ] && pass "$1 refused, nothing written" || fail "$1" "rc=$rc $out"
    rm -f "$tmp/bad.txt"
}
cp "$tmp/NOTICE.md.orig" "$fx/NOTICE.md"
gate_refused "rule 5: a file row with no exact-version line" "data/list.dat (scripts/brand/mpl-files.tsv line 4): no source line https://github.com/Alakazam-211/K2/tree/v1.2.3/data/list.dat"
notice_link "The list: https://github.com/Alakazam-211/K2/blob/v1.2.3/data/list.dat"
mpl_rows $'gone/*.dat\tMPL-2.0\tnothing' > "$fx/scripts/brand/mpl-files.tsv"
gate_refused "rule 5: a row that names nothing in the tree" "gone/*.dat (scripts/brand/mpl-files.tsv line 2): names no file in the tree"
mpl_rows $'# only a comment' > "$fx/scripts/brand/mpl-files.tsv"
gate_refused "rule 5: a list with no MPL-2.0 row" "scripts/brand/mpl-files.tsv has no MPL-2.0 row"
rm "$fx/scripts/brand/mpl-files.tsv"
gate_refused "rule 5: a tree without scripts/brand/mpl-files.tsv" "scripts/brand/mpl-files.tsv is missing: rule 5 checks the MPL-2.0 files it lists"
mpl_default
cp "$tmp/NOTICE.md.orig" "$fx/NOTICE.md"
notice_link "The list: https://github.com/Alakazam-211/K2/blob/v<version>/data/list.dat"
gate_refused "rule 3: the release-tag placeholder in the list" "holds the placeholder v<version>"
cp "$tmp/NOTICE.md.orig" "$fx/NOTICE.md"
notice_link "The list: https://github.com/Alakazam-211/K2/blob/v1.2.2/data/list.dat"
gate_refused "rule 3: a link to K2's source at another release" "links K2's source at v1.2.2, but package.json is 1.2.3"
cp "$tmp/NOTICE.md.orig" "$fx/NOTICE.md"
run "$tmp/git.json" alpha:1.0.0:MIT:MIT cssparser:0.29.6:MPL-2.0:MPL-2.0 foo-sys:0.1.0:MIT:MIT
python3 - "$tmp/git.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
for c in d["crates"]:
    if c["package"]["name"] == "cssparser":
        c["package"]["source"] = "git+https://example.test/rust-cssparser?rev=abc#abc"
for l in d["licenses"]:
    for u in l["used_by"]:
        if u["crate"]["name"] == "cssparser":
            u["crate"]["source"] = "git+https://example.test/rust-cssparser?rev=abc#abc"
json.dump(d, open(sys.argv[1], "w"))
PY
rc=0; out="$(merge "$tmp/bad.txt" g="$tmp/git.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"cssparser 0.29.6 (MPL-2.0, deny.toml exception): not a crates.io crate"* ]] \
    && pass "rule 5: an MPL-2.0 crate from anywhere but crates.io is refused" || fail "MPL git" "rc=$rc $out"
rm -f "$tmp/bad.txt"; rm -rf "$fx/data/list.dat"; mpl_default

echo "code vendored from others and marked publish = false (cargo-about skips it as private):"
mkdir -p "$fx/vendor/other/crates/oth" "$fx/vendor/other/crates/devonly" "$fx/crates/ownk2"
printf '[package]\nname = "oth"\nversion = "0.3.0"\n' > "$fx/vendor/other/crates/oth/Cargo.toml"
printf 'Apache License\nVersion 2.0\n' > "$fx/vendor/other/crates/oth/LICENSE"
printf 'Oth\nCopyright 2025 The Other Team\n' > "$fx/vendor/other/crates/oth/NOTICE"
printf 'devonly notice\n' > "$fx/vendor/other/crates/devonly/NOTICE"
vmeta() { # <oth's licence>
    python3 - "$fx" "$1" > "$fx/vmeta.json" <<'PY'
import json, sys
fx, lic = sys.argv[1], sys.argv[2]
def pk(name, ver, path, publish, license):
    return {"name": name, "version": ver, "id": f"path+file://{fx}/{path}#{name}@{ver}", "source": None, "license": license,
            "manifest_path": f"{fx}/{path}/Cargo.toml", "publish": publish, "repository": None, "authors": []}
pkgs = [pk("prog-a", "1.0.0", "crates/proga", [], "MIT"), pk("oth", "0.3.0", "vendor/other/crates/oth", [], lic),
        pk("devonly", "0.1.0", "vendor/other/crates/devonly", [], "MIT"), pk("ownk2", "0.1.0", "crates/ownk2", [], "MIT")]
ids = {p["name"]: p["id"] for p in pkgs}
nodes = [{"id": ids["prog-a"], "deps": [{"name": "oth", "pkg": ids["oth"], "dep_kinds": [{"kind": None}]},
                                        {"name": "devonly", "pkg": ids["devonly"], "dep_kinds": [{"kind": "dev"}]},
                                        {"name": "ownk2", "pkg": ids["ownk2"], "dep_kinds": [{"kind": None}]}]},
         {"id": ids["oth"], "deps": []}, {"id": ids["devonly"], "deps": []}, {"id": ids["ownk2"], "deps": []}]
print(json.dumps({"packages": pkgs, "resolve": {"nodes": nodes}}))
PY
}
vmeta Apache-2.0
rc=0; out="$(merge "$tmp/v.txt" --metadata "$fx/vmeta.json" prog-a="$tmp/a.json" 2>&1)" || rc=$?
[ "$rc" = 0 ] && grep -q "^oth 0.3.0  Apache-2.0  in this program's source (a path crate)$" "$tmp/v.txt" \
    && [[ "$(cat "$tmp/v.txt")" == *"Copyright 2025 The Other Team"* ]] && ! grep -q 'devonly\|ownk2' "$tmp/v.txt" \
    && grep -q '"oth 0.3.0"' "$tmp/v.txt.report" \
    && pass "a vendored crate marked publish = false that a program reaches is listed with its NOTICE; a dev-only one and K2's own are not" \
    || fail "vendored private" "rc=$rc $out $(grep -n 'oth\|devonly' "$tmp/v.txt" | head)"
vmeta GPL-3.0-only
rc=0; out="$(merge "$tmp/bad.txt" --metadata "$fx/vmeta.json" prog-a="$tmp/a.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"oth 0.3.0 (vendored, publish = false): 'GPL-3.0-only' is not met by deny.toml's allowlist"* ]] && [ ! -e "$tmp/bad.txt" ] \
    && pass "a vendored unpublished crate under a licence off the allowlist is refused" || fail "vendored gate" "rc=$rc $out"
rm -rf "$fx/vendor/other" "$fx/crates/ownk2" "$fx/vmeta.json"

echo "the section map (scripts/notices/sections.toml) and a list for part of the programs:"
cp "$fx/scripts/notices/sections.toml" "$tmp/sections.keep"
python3 - "$fx/scripts/notices/sections.toml" <<'PYS'
import sys
p = sys.argv[1]; s = open(p).read()
t = s.replace('[[section]]\nfile = "NOTICE.md"\nheading = "## Third-party: the last one"\nprefix = true\nships = ["crates/lastone"]\n', "")
assert t != s
open(p, "w").write(t)
PYS
rc=0; out="$(merge "$tmp/bad.txt" prog-a="$tmp/a.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"NOTICE.md: the section '## Third-party: the last one (MIT)' has no row in scripts/notices/sections.toml"* ]] && [ ! -e "$tmp/bad.txt" ] \
    && pass "a section with no row in the map is refused (no section drops out unseen)" || fail "unmapped" "rc=$rc $out"
cp "$tmp/sections.keep" "$fx/scripts/notices/sections.toml"
printf '\n[[section]]\nfile = "NOTICE.md"\nheading = "## Third-party: gone"\nships = ["all"]\n' >> "$fx/scripts/notices/sections.toml"
rc=0; out="$(merge "$tmp/bad.txt" prog-a="$tmp/a.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"no section of NOTICE.md starts '## Third-party: gone'"* ]] && pass "a row that names no section is refused" || fail "stale row" "rc=$rc $out"
cp "$tmp/sections.keep" "$fx/scripts/notices/sections.toml"
smeta() { # <root package> <dirs it reaches>...: a cargo metadata graph
    python3 - "$fx" "$@" > "$fx/smeta.json" <<'PY'
import json, sys
fx, root, dirs = sys.argv[1], sys.argv[2], sys.argv[3:]
pk = lambda n, d: {"name": n, "version": "0.1.0", "id": f"path+file://{fx}/{d}#{n}@0.1.0", "source": None, "license": "MIT",
                   "manifest_path": f"{fx}/{d}/Cargo.toml", "publish": [], "repository": None, "authors": []}
pkgs = [pk(root, "crates/" + root)] + [pk(d.rsplit("/", 1)[1], d) for d in dirs]
nodes = [{"id": pkgs[0]["id"], "deps": [{"name": p["name"], "pkg": p["id"], "dep_kinds": [{"kind": None}]} for p in pkgs[1:]]}] + \
        [{"id": p["id"], "deps": []} for p in pkgs[1:]]
print(json.dumps({"packages": pkgs, "resolve": {"nodes": nodes}}))
PY
}
smeta prog-a crates/vault
rc=0; out="$(merge "$tmp/s.txt" --metadata "$fx/smeta.json" prog-a="$tmp/a.json" 2>&1)" || rc=$?
s3="$(cat "$tmp/s.txt" 2>/dev/null || true)"
[ "$rc" = 0 ] && [[ "$s3" == *"### Public Suffix List (MPL-2.0)"* ]] && [[ "$s3" == *"## Earlier releases"* ]] \
    && [[ "$s3" != *"Glyphs for the file list"* ]] && [[ "$s3" != *"Not one of those either"* ]] \
    && grep -q '"NOTICE.md: ## Third-party: some icons (MIT)"' "$tmp/s.txt.report" && grep -q '"NOTICE.md: ## Third-party: the last one (MIT)"' "$tmp/s.txt.report" \
    && pass "a list carries the sections its programs ship (a folder they reach, all, public), and leaves out and reports the rest (app, another folder)" \
    || fail "scoped" "rc=$rc $out $(grep -A4 sections_left_out "$tmp/s.txt.report")"

echo "the project's own brands: K5 after the rename is K2's list, not a partner's:"
rc=0; out="$(K2_BRAND_DIR=brand/k5 merge "$tmp/k5.txt" --metadata "$fx/smeta.json" prog-a="$tmp/a.json" 2>&1)" || rc=$?
k5l="$(cat "$tmp/k5.txt" 2>/dev/null || true)"
[ "$rc" = 0 ] && [[ "$k5l" == *"## Earlier releases"* ]] && [[ "$k5l" == *"https://github.com/Alakazam-211/K2/blob/v1.2.3/crates/vault/data/public_suffix_list.dat"* ]] \
    && [[ "$k5l" != *"publicsuffix/list/blob"* ]] && grep -q '"source_contact": null' "$tmp/k5.txt.report" \
    && pass "brand/k5's list is the project's own: no source contact, the public-only offer kept, K2's source links kept" || fail "k5 own" "rc=$rc $out"
rc=0; out="$(K2_BRAND_DIR=brand/k5-preview merge "$tmp/k5p.txt" --metadata "$fx/smeta.json" prog-a="$tmp/a.json" 2>&1)" || rc=$?
[ "$rc" = 0 ] && grep -q '"source_contact": null' "$tmp/k5p.txt.report" && grep -qF "## Earlier releases" "$tmp/k5p.txt" \
    && pass "brand/k5-preview (the owner's side-by-side K5) is the project's own too" || fail "k5-preview own" "rc=$rc $out"
rc=0; out="$(K2_BRAND_DIR=brand/k5 merge "$tmp/bad.txt" --metadata "$fx/smeta.json" --source-contact x prog-a="$tmp/a.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"--source-contact is for a partner's list"* ]] && pass "brand/k5's list takes no source contact" || fail "k5 contact" "rc=$rc $out"

echo "a partner's list (it never names K2; its own contact):"
cp "$fx/scripts/notices/bundled.toml" "$tmp/bundled.keep"
sed -i.bak '/^builds = "public"$/d; /^builds_note = /d' "$fx/scripts/notices/bundled.toml"
rc=0; out="$(K2_BRAND_DIR=brand/xy merge "$tmp/bad.txt" --metadata "$fx/smeta.json" prog-a="$tmp/a.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"a xy build's list needs --source-contact <text>"* ]] && [ ! -e "$tmp/bad.txt" ] \
    && pass "a partner's list with no source contact is refused" || fail "no contact" "rc=$rc $out"
for c in "compliance@K2.Example" "https://source.k2.example/ask" "see github.com/ALAKAZAM-211/k2-source"; do
    rc=0; out="$(K2_BRAND_DIR=brand/xy merge "$tmp/bad.txt" --metadata "$fx/smeta.json" --source-contact "$c" prog-a="$tmp/a.json" 2>&1)" || rc=$?
    [ "$rc" = 1 ] && [[ "$out" == *"is K2's own contact"* ]] && [ ! -e "$tmp/bad.txt" ] \
        && pass "a partner's list with K2's own contact is refused ($c)" || fail "own contact $c" "rc=$rc $out"
    rm -f "$tmp/bad.txt"
done
rc=0; out="$(merge "$tmp/bad.txt" --source-contact x prog-a="$tmp/a.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"--source-contact is for a partner's list"* ]] && pass "K2's own list takes no source contact" || fail "k2 contact" "rc=$rc $out"
mkdir -p "$fx/scripts/brand"
printf '# rows\ncrates/vault/data/public_suffix_list.dat\tMPL-2.0\tthe list\n' > "$fx/scripts/brand/mpl-files.tsv"
rc=0; out="$(K2_BRAND_DIR=brand/xy merge "$tmp/xy.txt" --metadata "$fx/smeta.json" --source-contact "source@desk.example.invalid" prog-a="$tmp/a.json" 2>&1)" || rc=$?
xy="$(cat "$tmp/xy.txt" 2>/dev/null || true)"
[ "$rc" = 0 ] && [[ "$xy" != *"Alakazam-211/K2"* ]] && [[ "$xy" != *"## Earlier releases"* ]] \
    && [[ "$xy" == *"https://github.com/publicsuffix/list/blob/3929462652695bad04f0a27afb600974014a3c8b/public_suffix_list.dat"* ]] \
    && [[ "$xy" == *"For a copy of the file as this release ships it, ask: source@desk.example.invalid"* ]] \
    && [[ "$xy" == *"The file is included"*"unmodified"* ]] && [[ "$xy" == *"Fixture Desk"* || "$xy" != *"K2"* ]] \
    && pass "a partner's list: the Public Suffix List at its upstream commit, the partner's contact, no K2 link, no public-only section; rule 5 met by the upstream line" \
    || fail "partner list" "rc=$rc $out"
python3 - "$tmp/xy.txt" "$fx/LICENSE.md" <<'PYM' && pass "a partner's list carries the full MIT licence of the code (LICENSE.md: its copyright line and permission notice)" || fail "partner MIT" "$xy"
import sys
lst, lic = (open(p).read() for p in sys.argv[1:])
i = lst.index("7. NOTICE.md: the project's own notices, as they are")
assert lic.rstrip("\n") in lst[i:], "LICENSE.md is not in section 7"
assert "Copyright (c) 2025-2026 Alakazam Labs" in lic and "Permission is hereby granted" in lic
PYM
python3 - "$tmp/xy.txt" "$tmp/xy.txt.report" <<'PYK' && pass "a partner's list names no K2 in its own text" || fail "partner no K2" "$(grep -n 'K2' "$tmp/xy.txt" | head -5)"
import json, re, sys
lines = open(sys.argv[1]).read().split("\n")
spans = json.load(open(sys.argv[2]))["verbatim_lines"]
inside = {n for a, b in spans for n in range(a, b + 1)}
bad = [n for n, l in enumerate(lines, 1) if n not in inside and re.search(r"\bK2\b", l)]
assert not bad, bad[:5]
PYK
cp "$fx/scripts/notices/supplement.md" "$tmp/supplement.keep2"
printf '\n### A link left\n\nSee https://github.com/Alakazam-211/K2/blob/v1.2.3/README.md for more.\n' >> "$fx/scripts/notices/supplement.md"
printf '\n[[section]]\nfile = "scripts/notices/supplement.md"\nheading = "### A link left"\nships = ["all"]\n' >> "$fx/scripts/notices/sections.toml"
rc=0; out="$(K2_BRAND_DIR=brand/xy merge "$tmp/bad.txt" --metadata "$fx/smeta.json" --source-contact c prog-a="$tmp/a.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"links the Alakazam-211 organisation (a xy list names Fixture Desk"* ]] && [ ! -e "$tmp/bad.txt" ] \
    && pass "a partner's list that still links K2's repository is refused" || fail "partner K2 link" "rc=$rc $out"
cp "$tmp/supplement.keep2" "$fx/scripts/notices/supplement.md"; cp "$tmp/sections.keep" "$fx/scripts/notices/sections.toml"
python3 - "$tmp/xy.txt" <<'PYZ' && pass "K2's own texts in a partner's list: its notice names the partner, its widget library's licence is the MIT text under Alakazam Labs" || fail "partner own texts" "$xy"
import sys
s = open(sys.argv[1]).read()
assert "Fixture Desk uses it to show an estimate." in s
assert "K2 help button" not in s and "under K2's licence" not in s
i = s.index("`src/renderer/zen-lib/k2-png@1.0.1`: Alakazam Labs's own code, under the MIT License.")
# The MIT text under Alakazam Labs, printed here or (the same text as
# LICENSE.md, printed once) named.
near = s[i:i + 600]
assert ("Copyright (c) 2025-2026 Alakazam Labs" in near and "Permission is hereby granted" in near) or "The same text as NOTICE.md" in near
assert "Copyright (c) 2025-2026 Alakazam Labs" in s and "Permission is hereby granted, free of charge" in s
PYZ
grep -q '^gamma 0.3.0  MIT  https://crates.io/crates/gamma/0.3.0$' "$tmp/xy.txt" && grep -q '^gamma 0.3.0  MIT  https://github.com/Alakazam-211/gamma$' "$tmp/list.txt" \
    && pass "a crate from the Alakazam-211 organisation: K2's list links its repository, a partner's names its crates.io page" || fail "partner own crate" "$(grep '^gamma ' "$tmp/xy.txt" "$tmp/list.txt" 2>/dev/null)"
python3 - "$PY" <<'PYH' && pass "a path crate of the org's, with its homepage there too: a partner's list names it as in the program's source" || fail "partner own path crate" "the link with and without a partner (above)"
import importlib.util, sys
spec = importlib.util.spec_from_file_location("notices", sys.argv[1]); N = importlib.util.module_from_spec(spec); sys.modules["notices"] = N; spec.loader.exec_module(N)
pkg = {"name": "vp9", "version": "0.1.0", "source": None, "repository": "https://github.com/Alakazam-211/K2",
       "homepage": "https://github.com/Alakazam-211/K2/tree/main/crates/vp9"}
assert N.link(pkg) == "https://github.com/Alakazam-211/K2", N.link(pkg)
N.PARTNER_CLI = "xy"
assert N.link(pkg) == "in this program's source (a path crate)", N.link(pkg)
assert N.link(dict(pkg, repository="https://example.test/vp9", homepage=None)) == "https://example.test/vp9"
PYH
python3 - "$PY" "$tmp/leakroot" <<'PYL' && pass "a partner's list naming K5, or linking k2.dev, k5.dev or AlakazamLabs (bare or with a path), is refused; ordinary words with those letters are not; our own text's K5 is the partner's name" || fail "partner K5 and sites" "(above)"
import importlib.util, os, sys
spec = importlib.util.spec_from_file_location("notices", sys.argv[1]); N = importlib.util.module_from_spec(spec); sys.modules["notices"] = N; spec.loader.exec_module(N)
root = sys.argv[2]; os.makedirs(root, exist_ok=True)
def what(line):
    got = N.partner_leaks(root, line)
    return got[0][1] if got else None
caught = {
    "Built for K5 users.": "names K5",
    "the k5 command": "names K5",
    "K5's own code": "names K5",
    "See k2.dev for the docs.": "links k2.dev",
    "https://k5.dev/download": "links k5.dev",
    "Docs: https://K5.DEV/x": "links k5.dev",
    "https://github.com/AlakazamLabs/K5": "links the AlakazamLabs organisation",
    "git clone github.com/alakazamlabs/tools": "links the AlakazamLabs organisation",
    "https://github.com/AlakazamLabs": "links the AlakazamLabs organisation",
    "Made by AlakazamLabs.": "links the AlakazamLabs organisation",
    "https://github.com/Alakazam-211/K2": "links the Alakazam-211 organisation",
}
for line, want in caught.items():
    assert what(line) == want, (line, what(line), want)
for line in ("K25, MK5, K5x, K55, AK5, X-K5 and K5_", "krb5 and md5 sums", "mk2.dev and sk5.devices",
             "Copyright (c) 2026 Alakazam Labs", "Alakazam Labs/ and notAlakazamLabs/ and AlakazamLabsX/",
             "write to hello@alakazamlabs.com or see alakazamlabs.com"):
    assert what(line) is None, (line, N.partner_leaks(root, line))
assert N.neutral("K5 and K5's notes, K2 Cores, k5.dev", "Desk") == "Desk and Desk's notes, Cores, k5.dev", N.neutral("K5 and K5's notes, K2 Cores, k5.dev", "Desk")
PYL
NOTICES_ROOT="$ROOT" python3 - "$PY" "$tmp/yrsroot" <<'PYY' && pass "the yrs fork's NOTICE: left out of a partner's list (its LICENSE kept), kept in our own; another crate's NOTICE stays" || fail "partner yrs notice" "the leave-out (above)"
import importlib.util, os, pathlib, sys
spec = importlib.util.spec_from_file_location("notices", sys.argv[1]); N = importlib.util.module_from_spec(spec); sys.modules["notices"] = N; spec.loader.exec_module(N)
root = pathlib.Path(sys.argv[2]); yrs = root / "vendor/k2-mpc-base/vendor/yrs"; other = root / "vendor/other"
for d in (yrs, other):
    d.mkdir(parents=True, exist_ok=True)
    (d / "Cargo.toml").write_text("[package]\n")
crates = {("yrs", "0.28.0", "path"): {"pkg": {"manifest_path": str(yrs / "Cargo.toml")}},
          ("other", "1.0.0", "path"): {"pkg": {"manifest_path": str(other / "Cargo.toml")}}}
shipped = {("yrs", "0.28.0", "path"): [("LICENSE", "MIT text", None), ("NOTICE", "Changes on branch x", None)],
           ("other", "1.0.0", "path"): [("LICENSE", "MIT text", None), ("NOTICE", "Copyright (c) Other", None)]}
kept, left = N.partner_leave_out(shipped, crates, root)
assert [r for r, _t, _s in kept[("yrs", "0.28.0", "path")]] == ["LICENSE"], kept
assert [r for r, _t, _s in kept[("other", "1.0.0", "path")]] == ["LICENSE", "NOTICE"], kept
assert left == ["yrs 0.28.0: vendor/k2-mpc-base/vendor/yrs/NOTICE"], left
# The real tree has the file the rule names.
assert os.path.isfile(os.path.join(os.environ["NOTICES_ROOT"], N.PARTNER_LEAVE_OUT[0]))
PYY
partner_refused() { # name want: the fixture as it stands, refused
    local rc=0 out
    out="$(K2_BRAND_DIR=brand/xy merge "$tmp/bad.txt" --metadata "$fx/smeta.json" --source-contact c prog-a="$tmp/a.json" 2>&1)" || rc=$?
    [ "$rc" = 1 ] && [[ "$out" == *"$2"* ]] && [ ! -e "$tmp/bad.txt" ] && pass "$1" || fail "$1" "rc=$rc $out"
    rm -f "$tmp/bad.txt"
}
python3 - "$fx/scripts/notices/supplement.md" <<'PYV'
import sys
p = sys.argv[1]; s = open(p).read()
s = s.replace("~~~~text\nSupplement file text.\n~~~~", "~~~~text\nSupplement file text, from k2 itself.\n~~~~")
open(p, "w").write(s)
PYV
partner_refused "a partner's list naming K2 inside a verbatim text (any case) is refused" "names K2 (a xy list names Fixture Desk"
cp "$tmp/supplement.keep2" "$fx/scripts/notices/supplement.md"
python3 - "$fx/scripts/notices/supplement.md" <<'PYL'
import sys
p = sys.argv[1]; s = open(p).read()
s = s.replace("### An MPL-2.0 file", "#### A lower-case link\n\nSee raw.githubusercontent.com/alakazam-211/k2/v1.2.3/x.\n\n### An MPL-2.0 file", 1)
open(p, "w").write(s)
PYL
partner_refused "a partner's list linking alakazam-211 on any host, any case, is refused" "links the Alakazam-211 organisation"
printf '[[allow]]\ntext = "See raw.githubusercontent.com/alakazam-211/k2/v1.2.3/x."\nwhere = "a fixture"\nreason = "a test entry"\n' > "$fx/scripts/notices/partner-allow.toml"
rc=0; out="$(K2_BRAND_DIR=brand/xy merge "$tmp/xyok.txt" --metadata "$fx/smeta.json" --source-contact c prog-a="$tmp/a.json" 2>&1)" || rc=$?
[ "$rc" = 0 ] && pass "a line the allow-list names goes through" || fail "partner allow" "rc=$rc $out"
printf '[[allow]]\ntext = "See raw.githubusercontent.com/alakazam-211/k2/v1.2.3/x."\n' > "$fx/scripts/notices/partner-allow.toml"
partner_refused "an allow-list entry with no reason is refused" "every entry has a text or a pattern, and its reason"
rm -f "$fx/scripts/notices/partner-allow.toml"
cp "$tmp/supplement.keep2" "$fx/scripts/notices/supplement.md"
# K2's internal names in a partner's list: the checks' comments, the programs'
# names, K2's paths and the Contents line of a section left out. Our own lists
# keep every one of them, byte for byte.
cat > "$tmp/internal.py" <<'PYI'
import sys
p = sys.argv[1]; s = open(p).read()
s = s.replace("# Supplement\n", """# Supplement

Each `BEGIN FILE` block is that file, byte for byte; a check
compares each one. An `IN THE GENERATED LIST` line names
files the list already carries.

Contents

- Earlier releases (and what they held)
- Licence texts no package ships
""", 1)
a = "### A notice K2 wrote\n\n"
assert a in s
s = s.replace(a, a + """The vault (`crates/k2-vault`) embeds two files.
Prices: `crates/k2-core/data/prices.json`, refreshed into `~/.k2/usage/prices.json`; the copy k2-core already links.
Drawn by the `k2-deckrender` process; the `k2:board@1` widget; the Board tab for `.k5board` files.
The kit `vendor/k2-mpc-base`, its crate `k2_mpc_dxf::testgen`, and `src/renderer/zen-lib/k2-help@1.0.1/`.

`data/sup.txt`:

<!-- IN THE GENERATED LIST: data/sup.txt -->

`data/k2notice.txt`:

""", 1)
open(p, "w").write(s)
PYI
python3 "$tmp/internal.py" "$fx/scripts/notices/supplement.md"
cp "$fx/scripts/notices/supplement.md" "$tmp/supplement.internal"
rc=0; out="$(K2_BRAND_DIR=brand/xy merge "$tmp/xyi.txt" --metadata "$fx/smeta.json" --source-contact c k2-daemon="$tmp/a.json" 2>&1)" || rc=$?
xyi="$(cat "$tmp/xyi.txt" 2>/dev/null || true)"
[ "$rc" = 0 ] && ! grep -q '<!--\|BEGIN FILE\|IN THE GENERATED LIST' "$tmp/xyi.txt" \
    && [[ "$xyi" == *$'Where a heading or a file name below has no text under it, its text is in\nthe sections above.\n'* ]] \
    && [[ "$xyi" == *$'\n`data/sup.txt`:\n\n`data/k2notice.txt`:\n\n~~~~text\n'* ]] \
    && pass "a partner's list carries none of the checks' comments, and says where a named file's text is" || fail "partner comments" "rc=$rc $out $(grep -n '<!--\|BEGIN FILE' "$tmp/xyi.txt" 2>/dev/null | head -5)"
[ "$rc" = 0 ] && [[ "$xyi" == *"built into these programs: the daemon."* ]] && [[ "$xyi" == *"libraries the daemon carries"* ]] && ! grep -q 'k2-daemon' "$tmp/xyi.txt" \
    && pass "a partner's list names the programs by what they are, in its opening and in section 6" || fail "partner programs" "rc=$rc $(grep -n 'these programs:\|JavaScript libraries\|k2-daemon' "$tmp/xyi.txt" 2>/dev/null)"
[ "$rc" = 0 ] && [[ "$xyi" == *$'\nThe vault embeds two files.\nPrices: `core/data/prices.json`, refreshed into `<data folder>/usage/prices.json`; the copy the core library already links.\nDrawn by the `deckrender` process; the `board@1` widget; the Board tab for board files.\nThe kit `vendor/k2-mpc-base`, its crate `k2_mpc_dxf::testgen`, and `src/renderer/zen-lib/k2-help@1.0.1/`.\n'* ]] \
    && pass "a partner's list: K2's own paths and names made neutral, real package names kept" || fail "partner paths" "rc=$rc $(grep -n 'embeds two\|^Prices\|^Drawn\|^The kit' "$tmp/xyi.txt" 2>/dev/null)"
[ "$rc" = 0 ] && ! grep -q '^- Earlier releases' "$tmp/xyi.txt" && grep -qx -- '- Licence texts no package ships' "$tmp/xyi.txt" \
    && pass "a partner's list has no Contents line for a section it leaves out" || fail "partner contents" "rc=$rc $(grep -n '^- ' "$tmp/xyi.txt" 2>/dev/null | tail -4)"
# Our own lists, from the same files: K2's and K5's the same bytes, and the
# supplement in them as it is.
rc=0; out="$(merge "$tmp/k2i.txt" k2-daemon="$tmp/a.json" 2>&1 && K2_BRAND_DIR=brand/k5 merge "$tmp/k5i.txt" k2-daemon="$tmp/a.json" 2>&1)" || rc=$?
[ "$rc" = 0 ] && cmp -s "$tmp/k2i.txt" "$tmp/k5i.txt" && python3 - "$tmp/k2i.txt" "$tmp/supplement.internal" <<'PYO' \
    && pass "K2's and K5's lists keep the comments, the names, the paths and the Contents line, as the supplement has them" || fail "own lists unchanged" "rc=$rc $out"
import sys
lst, sup = (open(p).read() for p in sys.argv[1:])
assert "built into these programs: k2-daemon." in lst and "libraries k2-daemon carries" in lst
sec = lst[lst.index("8. The notices no package's own files supply"):]
fence, missing = False, []
for line in sup.split("\n"):
    if line.startswith("~~~~"):
        fence = not fence
    elif not fence and line not in sec.split("\n"):
        missing.append(line)
assert not missing, missing[:5]
PYO
# Every program we ship has a name a partner's list can use.
python3 - "$PY" "$(bash "$ROOT/scripts/ci/cargo-deny.sh" shipped)" <<'PYR' && pass "every shipped program has a role for a partner's list; one without is refused" || fail "program roles"
import importlib.util, sys
spec = importlib.util.spec_from_file_location("notices", sys.argv[1]); N = importlib.util.module_from_spec(spec); sys.modules["notices"] = N; spec.loader.exec_module(N)
names = [l.split(":")[1] for l in sys.argv[2].split()]
assert len(names) > 5 and "k2-daemon" in names
for n in names:
    assert N.internal_name(N.program_role(n)) is None and n not in N.program_role(n), n
try:
    N.program_role("k2-newcomer")
except SystemExit:
    pass
else:
    raise AssertionError("k2-newcomer has no role and was let through")
PYR
# NOTICE.md's T3 Code sections name the pane's crates; a partner's list doesn't.
python3 - "$PY" "$ROOT/NOTICE.md" <<'PYT' && pass "NOTICE.md's T3 Code sections name none of the project's crates in a partner's list" || fail "partner T3 Code sections" "see above"
import importlib.util, re, sys
spec = importlib.util.spec_from_file_location("notices", sys.argv[1]); N = importlib.util.module_from_spec(spec); sys.modules["notices"] = N; spec.loader.exec_module(N)
N.PARTNER_CLI = "xy"
secs = [s for s in re.split(r"(?m)^(?=## )", open(sys.argv[2]).read()) if s.startswith("## Third-party: T3 Code")]
assert len(secs) == 3 and any("crates/k5-agent-proto" in s for s in secs), len(secs)
for line in N.neutral("".join(secs), "Globex Desk").split("\n"):
    assert N.internal_name(line) is None, line
PYT
# The scan: the same names inside a verbatim text, where nothing rewrites them.
for leak in '<!-- BEGIN FILE: data/x -->' 'see IN THE GENERATED LIST' 'kept in ~/.k2/usage' 'from crates/k2-core/src/x.rs' 'under crates/k2-*' 'run by k2-ptyd' 'the k2:board@1 widget' 'a .k5board file'; do
    python3 - "$tmp/supplement.keep2" "$fx/scripts/notices/supplement.md" "$leak" <<'PYS'
import sys
s = open(sys.argv[1]).read(); a = "\nSupplement file text.\n"
assert a in s
open(sys.argv[2], "w").write(s.replace(a, f"\nSupplement file text, {sys.argv[3]}.\n"))
PYS
    partner_refused "a partner's list with an internal name in a verbatim text is refused ($leak)" "holds K2's internal"
done
python3 - "$tmp/supplement.keep2" "$fx/scripts/notices/supplement.md" <<'PYS'
import sys
s = open(sys.argv[1]).read(); a = "\nSupplement file text.\n"
open(sys.argv[2], "w").write(s.replace(a, "\nBuilds on k2-mpc-base and k2-mpc-opc; k2-yrs, tag k2-yrs-0.28.0-k2.6.5; k2-thread@1.1.1.\n"))
PYS
rc=0; out="$(K2_BRAND_DIR=brand/xy merge "$tmp/xyn.txt" --metadata "$fx/smeta.json" --source-contact c prog-a="$tmp/a.json" 2>&1)" || rc=$?
[ "$rc" = 0 ] && grep -q '^Builds on k2-mpc-base and k2-mpc-opc; k2-yrs, tag' "$tmp/xyn.txt" \
    && pass "real package names in a verbatim text go through as they are" || fail "partner package names" "rc=$rc $out"
# A file the supplement says the list carries above must be there.
printf 'A text the list has nowhere.\n' > "$fx/data/nowhere.txt"
cp "$tmp/supplement.keep2" "$fx/scripts/notices/supplement.md"
python3 - "$fx/scripts/notices/supplement.md" <<'PYN'
import sys
p = sys.argv[1]; s = open(p).read(); a = "### A notice K2 wrote\n\n"
open(p, "w").write(s.replace(a, a + "<!-- IN THE GENERATED LIST: data/nowhere.txt -->\n\n", 1))
PYN
partner_refused "a partner's list that lacks a text the supplement says it carries is refused" "carries this file's text above, and it doesn't: data/nowhere.txt"
rm -f "$fx/data/nowhere.txt"
# The real allow-list: a multiplayer kit's row names its maker and version,
# never its repository; Sew's crates' mirror is linked, in words that never
# name K2.
cp "$tmp/supplement.keep2" "$fx/scripts/notices/supplement.md"
cp "$ROOT/scripts/notices/partner-allow.toml" "$fx/scripts/notices/partner-allow.toml"
notice_rows() { # <lines>: into the shipped section "A notice K2 wrote", before its file
    python3 - "$fx/scripts/notices/supplement.md" "$1" <<'PYS'
import sys
p, add = sys.argv[1], sys.argv[2]; s = open(p).read()
a = "### A notice K2 wrote\n\n"
assert a in s
open(p, "w").write(s.replace(a, a + add + "\n\n", 1))
PYS
}
notice_rows "| **Upstream** | Alakazam Labs (K2 Cores), \`Alakazam-211/k2-mpc-base\`, tag \`v0.24.0\` (\`1ddeb73\`) |
K2's app can carry voice calls with Sew's crates (their source is Sew's public mirror, [Alakazam-211/sew-crates](https://github.com/Alakazam-211/sew-crates)), pinned by version.
Also printed by \`k2 study email\`."
rc=0; out="$(K2_BRAND_DIR=brand/xy merge "$tmp/xys.txt" --metadata "$fx/smeta.json" --source-contact c prog-a="$tmp/a.json" 2>&1)" || rc=$?
xys="$(cat "$tmp/xys.txt" 2>/dev/null || true)"
[ "$rc" = 0 ] && [[ "$xys" == *'| **Upstream** | Alakazam Labs (Cores), `v0.24.0`'* || "$xys" == *'| **Upstream** | Alakazam Labs (Cores), tag `v0.24.0` (`1ddeb73`) |'* ]] && [[ "$xys" != *"k2-mpc-base\`"* ]] \
    && pass "a multiplayer kit's row in a partner's list: Alakazam Labs (Cores) and its version, no repository" || fail "partner kit row" "rc=$rc $out $(grep -n 'Upstream' "$tmp/xys.txt" 2>/dev/null)"
sew="$(grep -F 'sew-crates' "$tmp/xys.txt" 2>/dev/null || true)"
[ "$rc" = 0 ] && [[ "$sew" == "Fixture Desk's app can carry voice calls with Sew's crates (their source is Sew's public mirror, [Alakazam-211/sew-crates](https://github.com/Alakazam-211/sew-crates)), pinned by version." ]] \
    && pass "the Sew mirror's line goes through the allow-list, its own words naming no K2" || fail "partner sew line" "rc=$rc [$sew] $out"
[ "$rc" = 0 ] && [[ "$xys" == *'Also printed by `xy study email`.'* ]] \
    && pass "a K2 command our own text names is the partner's command in its list" || fail "partner command" "rc=$rc $(grep -n 'printed by' "$tmp/xys.txt" 2>/dev/null)"
cp "$tmp/supplement.keep2" "$fx/scripts/notices/supplement.md"
notice_rows "| **Upstream** | [k2-mpc-cad](https://github.com/Alakazam-211/k2-mpc-cad), tag \`v0.5.0\` |"
partner_refused "a partner's list linking a multiplayer kit's repository is refused" "links the Alakazam-211 organisation"
cp "$tmp/supplement.keep2" "$fx/scripts/notices/supplement.md"
notice_rows "Voice for K2 (their source is Sew's public mirror, [Alakazam-211/sew-crates](https://github.com/Alakazam-211/sew-crates))."
python3 - "$fx/scripts/notices/supplement.md" <<'PYW'
import sys
p = sys.argv[1]; s = open(p).read()
open(p, "w").write(s.replace("Voice for K2 (their", "Voice for `k2` itself, K2's (their"))
PYW
partner_refused "an allowed line that names K2 is refused all the same" "names K2 (a xy list names Fixture Desk"
rm -f "$fx/scripts/notices/partner-allow.toml"
cp "$tmp/supplement.keep2" "$fx/scripts/notices/supplement.md"
cp "$fx/LICENSE.md" "$tmp/LICENSE.keep"
printf 'MIT License\n\nCopyright (c) 2025-2026 Alakazam Labs\n\nAll rights reserved.\n' > "$fx/LICENSE.md"
rc=0; out="$(K2_BRAND_DIR=brand/xy merge "$tmp/bad.txt" --metadata "$fx/smeta.json" --source-contact c prog-a="$tmp/a.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"a xy list lacks the MIT licence of the code it is built from"* ]] && [ ! -e "$tmp/bad.txt" ] \
    && pass "a partner's list without the MIT permission notice is refused" || fail "partner MIT missing" "rc=$rc $out"
printf 'MIT License\n\nCopyright (c) 2025-2026 Alakazam Labs, for K2\n\nPermission is hereby granted (K2).\n' > "$fx/LICENSE.md"
rc=0; out="$(K2_BRAND_DIR=brand/xy merge "$tmp/xy3.txt" --metadata "$fx/smeta.json" --source-contact c prog-a="$tmp/a.json" 2>&1)" || rc=$?
[ "$rc" = 0 ] && grep -qx 'Copyright (c) 2025-2026 Alakazam Labs' "$tmp/xy3.txt" && grep -q '^The above copyright notice and this permission notice shall be included in all$' "$tmp/xy3.txt" \
    && ! grep -q 'for K2\|(K2)' "$tmp/xy3.txt" \
    && pass "a LICENSE.md that names a brand gives way to the MIT text under Alakazam Labs's copyright line" || fail "partner MIT neutral" "rc=$rc $out"
cp "$tmp/LICENSE.keep" "$fx/LICENSE.md"
python3 - "$fx/crates/vault/data/public_suffix_list.dat" <<'PYC'
import sys
p = sys.argv[1]; s = open(p).read(); open(p, "w").write(s.replace("3929462652695bad04f0a27afb600974014a3c8b", "0000000000000000000000000000000000000000"))
PYC
cp "$fx/crates/vault/data/public_suffix_list.dat" "$tmp/psl.changed"
rc=0; out="$(K2_BRAND_DIR=brand/xy merge "$tmp/xy2.txt" --metadata "$fx/smeta.json" --source-contact c prog-a="$tmp/a.json" 2>&1)" || rc=$?
[ "$rc" = 0 ] && grep -q 'publicsuffix/list/blob/0000000000000000000000000000000000000000/public_suffix_list.dat' "$tmp/xy2.txt" \
    && pass "the partner's Public Suffix List pointer follows the commit the embedded list names" || fail "psl commit" "rc=$rc $out"
cp "$tmp/bundled.keep" "$fx/scripts/notices/bundled.toml"; rm -f "$fx/scripts/notices/bundled.toml.bak" "$fx/smeta.json"; mpl_default
python3 - "$fx/crates/vault/data/public_suffix_list.dat" <<'PYC'
import sys
p = sys.argv[1]; s = open(p).read(); open(p, "w").write(s.replace("0000000000000000000000000000000000000000", "3929462652695bad04f0a27afb600974014a3c8b"))
PYC

echo "the placeholder:"
rc=0; out="$(bash "$SH" placeholder-check 2>&1)" || rc=$?
[ "$rc" = 0 ] && pass "the committed resources/third-party-notices.txt is the placeholder" || fail "committed placeholder" "rc=$rc $out"
python3 "$PY" placeholder > "$tmp/ph.txt"
cmp -s "$tmp/ph.txt" "$ROOT/resources/third-party-notices.txt" && pass "notices.py placeholder prints it byte for byte" || fail "placeholder bytes" "differ"
cp "$tmp/list.txt" "$tmp/real.txt"
rc=0; out="$(python3 "$PY" check-placeholder "$tmp/real.txt" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"is not the placeholder"* ]] && pass "a real list where git holds the placeholder is refused" || fail "real committed" "rc=$rc $out"
grep -q '^THIRD-PARTY-NOTICES-PLACEHOLDER:not-generated$' "$ROOT/resources/third-party-notices.txt" \
    && pass "the placeholder carries its marker line" || fail "marker line" "missing"

echo "the release check:"
# A binary embeds the list compressed (scripts/notices/rust/: a header, the
# length, the zlib stream); notices.py embed-blob makes the same.
python3 "$PY" embed-blob "$tmp/list.txt" "$tmp/list.z"
python3 "$PY" embed-blob "$ROOT/resources/third-party-notices.txt" "$tmp/ph.z"
printf 'ELF....' > "$tmp/bin-ok"; cat "$tmp/list.z" >> "$tmp/bin-ok"; printf '....' >> "$tmp/bin-ok"
cp "$tmp/list.txt" "$tmp/asset.txt"
rc=0; out="$(bash "$SH" release-check "$tmp/list.txt" --asset "$tmp/asset.txt" --embedded "$tmp/bin-ok" 2>&1)" || rc=$?
[ "$rc" = 0 ] && [[ "$out" == *"2 file(s) hold it"* ]] && pass "a generated list, its asset and a binary that holds it pass" || fail "release ok" "rc=$rc $out"
rel_refused() { # name want args...
    local name="$1" want="$2" rc=0 out; shift 2
    out="$(bash "$SH" release-check "$@" 2>&1)" || rc=$?
    [ "$rc" = 1 ] && [[ "$out" == *"$want"* ]] && pass "$name refused" || fail "$name" "rc=$rc $out"
}
rel_refused "the placeholder as the release's list" "is the placeholder: generate the list" "$ROOT/resources/third-party-notices.txt"
printf 'x\n' >> "$tmp/asset.txt"
rel_refused "an asset that differs by a byte" "is not byte-identical" "$tmp/list.txt" --asset "$tmp/asset.txt"
{ cat "$tmp/list.z"; cat "$tmp/ph.z"; } > "$tmp/bin-ph"
rel_refused "a binary that also holds the placeholder (compressed)" "holds the placeholder marker" "$tmp/list.txt" --embedded "$tmp/bin-ph"
{ cat "$tmp/list.z"; cat "$tmp/ph.txt"; } > "$tmp/bin-ph2"
rel_refused "a binary that holds the placeholder uncompressed" "holds the placeholder marker" "$tmp/list.txt" --embedded "$tmp/bin-ph2"
cat "$tmp/ph.z" > "$tmp/bin-old"
rel_refused "a binary built before the list" "holds the placeholder marker" "$tmp/list.txt" --embedded "$tmp/bin-old"
{ printf 'ELF'; cat "$tmp/list.txt"; } > "$tmp/bin-plain"
rel_refused "a binary with the list uncompressed only (an old build)" "holds no compressed notices" "$tmp/list.txt" --embedded "$tmp/bin-plain"
printf 'one more line\n' | cat "$tmp/list.txt" - > "$tmp/list-other.txt"
python3 "$PY" embed-blob "$tmp/list-other.txt" "$tmp/other.z"
cat "$tmp/other.z" > "$tmp/bin-other"
rel_refused "a binary with another list" "a compressed copy decompresses to other bytes" "$tmp/list.txt" --embedded "$tmp/bin-other"
printf 'hello\n' > "$tmp/notalist.txt"
rel_refused "a file that is not a generated list" "is not a generated list" "$tmp/notalist.txt"

echo "install and generate (stub curl, cargo and cargo-about):"
mkdir -p "$tmp/stub"
cat > "$tmp/stub/curl" <<'EOF'
#!/usr/bin/env bash
# Writes a tarball that is not the pinned one.
while [ $# -gt 0 ]; do case "$1" in -o) out="$2"; shift ;; esac; shift; done
printf 'not cargo-about' > "$out"
EOF
chmod +x "$tmp/stub/curl"
rc=0; out="$(PATH="$tmp/stub:$PATH" bash "$SH" install "$tmp/tools" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"sha256 mismatch"* ]] && [ ! -e "$tmp/tools/cargo-about" ] \
    && pass "a download that is not the pinned tarball is refused, nothing installed" || fail "install mismatch" "rc=$rc $out"
pins="$(grep -cE '^ *(Linux-x86_64|Linux-aarch64|Darwin-arm64)\) +echo "[a-z0-9_-]+ [0-9a-f]{64} [0-9a-f]{64}"' "$SH" || true)"
[ "$pins" = 3 ] && pass "three pinned builds, each with its tarball's and its binary's sha256" || fail "pins" "found $pins"
# The install's checks, on a fake release: the script sourced (functions
# only), its pins replaced by the fake tarball's and binary's sums.
fk="$tmp/fake-rel"; mkdir -p "$fk/cargo-about-0.9.3-fake-target"
printf '#!/usr/bin/env bash\necho "cargo-about 0.9.3"\n' > "$fk/cargo-about-0.9.3-fake-target/cargo-about"
chmod +x "$fk/cargo-about-0.9.3-fake-target/cargo-about"
tar -czf "$fk/good.tar.gz" -C "$fk" cargo-about-0.9.3-fake-target
fsum() { python3 -c 'import hashlib,sys;print(hashlib.sha256(open(sys.argv[1],"rb").read()).hexdigest())' "$1"; }
tsum="$(fsum "$fk/good.tar.gz")" bsum="$(fsum "$fk/cargo-about-0.9.3-fake-target/cargo-about")"
mkdir -p "$tmp/stub-rel"
cat > "$tmp/stub-rel/curl" <<EOF
#!/usr/bin/env bash
while [ \$# -gt 0 ]; do case "\$1" in -o) out="\$2"; shift ;; esac; shift; done
cp "$fk/good.tar.gz" "\$out"
EOF
chmod +x "$tmp/stub-rel/curl"
fake_install() { # <dir> <tarball sum> <binary sum>
    (FAKE_PINS="fake-target $2 $3"; PATH="$tmp/stub-rel:$PATH"; source "$SH"; asset() { echo "$FAKE_PINS"; }; install "$1") 2>&1
}
rc=0; out="$(fake_install "$tmp/ft" "$tsum" "$bsum")" || rc=$?
[ "$rc" = 0 ] && cmp -s "$tmp/ft/cargo-about" "$fk/cargo-about-0.9.3-fake-target/cargo-about" && [ ! -e "$tmp/ft/cargo-about.sha256" ] \
    && pass "a tarball and binary that match their pins install (no sidecar decides anything)" || fail "fake install" "rc=$rc $out"
rc=0; out="$(fake_install "$tmp/ft" "$tsum" "$bsum")" || rc=$?
[ "$rc" = 0 ] && [[ "$out" == *"already at $tmp/ft/cargo-about (sha256 ok)"* ]] \
    && pass "an install already there is re-hashed, and used when it is the pinned binary" || fail "fake reinstall" "rc=$rc $out"
mkdir -p "$tmp/ft"
printf '#!/usr/bin/env bash\necho "cargo-about 0.9.3"\n# swapped\n' > "$tmp/ft/cargo-about"; cp "$tmp/ft/cargo-about" "$tmp/swapped"
printf '%s' "$tsum" > "$tmp/ft/cargo-about.sha256"
rc=0; out="$(fake_install "$tmp/ft" "$tsum" "$bsum")" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"REFUSED: $tmp/ft/cargo-about is not the pinned cargo-about 0.9.3"*"its sha256 is $(fsum "$tmp/swapped"), the pin is $bsum"* ]] \
    && cmp -s "$tmp/ft/cargo-about" "$tmp/swapped" \
    && pass "a swapped binary beside an intact sidecar is refused loudly, naming both sums, and not replaced" || fail "swapped binary" "rc=$rc $out"
rc=0; out="$(fake_install "$tmp/ft2" "$tsum" "$(printf '0%.0s' $(seq 64))")" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"REFUSED: the cargo-about in cargo-about-0.9.3-fake-target.tar.gz has sha256 $bsum, the pin is 0000"* ]] && [ ! -e "$tmp/ft2/cargo-about" ] \
    && pass "a tarball whose binary is not its pin is refused, nothing installed" || fail "tarball binary pin" "rc=$rc $out"
grep -q '^CARGO_ABOUT_VERSION="[0-9]*\.[0-9]*\.[0-9]*"$' "$SH" && pass "cargo-about pinned to an exact version" || fail "version pin" "no exact version"

# A tree the script runs on: itself, notices.py, cargo-deny.sh (for
# SHIPPED), and the fixture's deny.toml, NOTICE.md, Cargo.lock and crates.
gt="$tmp/gen"
mkdir -p "$gt/scripts/notices" "$gt/scripts/ci" "$gt/scripts/lib" "$gt/resources" "$gt/crates/one" "$gt/crates/two"
# notices.py reads the release repo's names from its own tree.
cp "$ROOT/scripts/lib/release-repo.sh" "$gt/scripts/lib/"
cp "$SH" "$PY" "$ROOT/scripts/notices/npm_notices.py" "$ROOT/scripts/notices/clarify.py" "$ROOT/scripts/notices/mode" "$gt/scripts/notices/"
cp "$fx/deny.toml" "$fx/NOTICE.md" "$fx/Cargo.lock" "$gt/"
cp "$fx/scripts/notices/supplement.md" "$fx/scripts/notices/sections.toml" "$gt/scripts/notices/"
mkdir -p "$gt/scripts/brand" && cp "$fx/scripts/brand/mpl-files.tsv" "$gt/scripts/brand/"
mkdir -p "$gt/crates/lastone" && cp "$fx/crates/lastone/Cargo.toml" "$gt/crates/lastone/" && cp "$fx/package.json" "$gt/" && mkdir -p "$gt/crates/vault/data" && cp "$fx/crates/vault/Cargo.toml" "$gt/crates/vault/" && cp "$fx/crates/vault/data/public_suffix_list.dat" "$gt/crates/vault/data/"
printf '# fixture\nK2_HELPERS_LINUX=("ptyd" "export" "deskd" "pane")\nK2_HELPERS_MACOS=("ptyd" "export" "pane")\n' > "$gt/scripts/linux-ptyd-embed.sh"
mkdir -p "$gt/crates/k2-daemon"
cp -R "$fx/src" "$gt/"
cp -R "$fx/crates/k2-daemon/src" "$gt/crates/k2-daemon/"
mkdir -p "$gt/brand/k2"; printf 'id = "k2"\n' > "$gt/brand/k2/brand.toml"
printf '[package]\nname = "one"\n' > "$gt/crates/one/Cargo.toml"
printf '[package]\nname = "two"\n' > "$gt/crates/two/Cargo.toml"
printf '#!/usr/bin/env bash\ncase "$1" in shipped) printf "%%s\\n" ${STUB_SHIPPED:-crates/one:one crates/two:two} ;; *) exit 2 ;; esac\n' > "$gt/scripts/ci/cargo-deny.sh"
python3 "$PY" placeholder > "$gt/resources/third-party-notices.txt"
run "$tmp/one.json" alpha:1.0.0:MIT:MIT beta:2.1.0:"MIT OR Apache-2.0":Apache-2.0
run "$tmp/two.json" alpha:1.0.0:MIT:MIT
cat > "$tmp/stub/cargo" <<EOF
#!/usr/bin/env bash
case "\$*" in
    "fetch --locked") echo fetched >> "$tmp/cargo.log" ;;
    "metadata --locked --offline --format-version 1") echo '{"packages": [], "resolve": {"nodes": []}}' ;;
    *) echo "stub cargo: unexpected \$*" >&2; exit 9 ;;
esac
EOF
cat > "$tmp/stub/cargo-about" <<EOF
#!/usr/bin/env bash
[ "\$1" = --version ] && { echo "cargo-about 0.9.3"; exit 0; }
echo "\$*" >> "$tmp/about.log"
while [ \$# -gt 0 ]; do case "\$1" in --manifest-path) m="\$2"; shift ;; -o) o="\$2"; shift ;; -c) c="\$2"; shift ;; esac; shift; done
grep -q '^accepted = \["Apache-2.0", "MIT"\]$' "\$c" || { echo "stub cargo-about: about.toml not from deny.toml" >&2; exit 9; }
case "\$m" in */one/Cargo.toml) cp "$tmp/one.json" "\$o" ;; */two/Cargo.toml|*/k2-*/Cargo.toml|*/k5-agent/Cargo.toml) cp "$tmp/two.json" "\$o" ;; *) exit 9 ;; esac
EOF
chmod +x "$tmp/stub/cargo" "$tmp/stub/cargo-about"
rc=0; out="$(PATH="$tmp/stub:$PATH" bash "$gt/scripts/notices/third-party-notices.sh" generate --report "$tmp/gen.report" 2>&1)" || rc=$?
[ "$rc" = 0 ] && [[ "$out" == *"2 shipped crates -> $gt/resources/third-party-notices.txt"* ]] \
    && pass "generate runs cargo-about once per SHIPPED crate and writes the placeholder's place" || fail "generate" "rc=$rc $out"
[ "$(grep -c -- '--frozen --fail --format json' "$tmp/about.log" 2>/dev/null)" = 2 ] && grep -q -- '--manifest-path .*/crates/two/Cargo.toml' "$tmp/about.log" \
    && pass "each run is --frozen, --fail, JSON, its own manifest" || fail "run flags" "$(cat "$tmp/about.log" 2>/dev/null)"
grep -q -- '--all-features\|--workspace' "$tmp/about.log" && fail "features" "a run widened the graph" || pass "never --all-features or --workspace"
[ "$(cat "$tmp/cargo.log" 2>/dev/null)" = fetched ] && pass "cargo fetch --locked first, once" || fail "fetch" "$(cat "$tmp/cargo.log" 2>/dev/null)"
head -1 "$gt/resources/third-party-notices.txt" | grep -qx 'THIRD-PARTY NOTICES' && pass "the written file is a generated list" || fail "written" "$(head -3 "$gt/resources/third-party-notices.txt")"
printf '#!/usr/bin/env bash\necho "cargo-about 0.9.2"\n' > "$tmp/stub/old-about"; chmod +x "$tmp/stub/old-about"
rc=0; out="$(PATH="$tmp/stub:$PATH" bash "$gt/scripts/notices/third-party-notices.sh" generate "$tmp/stub/old-about" --out "$tmp/x.txt" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"is not cargo-about 0.9.3"* ]] && pass "another cargo-about version is refused" || fail "version" "rc=$rc $out"

echo "a list for some of the programs (-p), and the helpers k2-daemon embeds:"
rc=0; : > "$tmp/about.log"; out="$(PATH="$tmp/stub:$PATH" bash "$gt/scripts/notices/third-party-notices.sh" generate -p one --out "$tmp/p-one.txt" 2>&1)" || rc=$?
[ "$rc" = 0 ] && [[ "$out" == *"1 shipped crates -> $tmp/p-one.txt"* ]] && [ "$(grep -c -- '--manifest-path' "$tmp/about.log")" = 1 ] && grep -q '/crates/one/Cargo.toml' "$tmp/about.log" \
    && pass "-p one runs cargo-about for that program only" || fail "-p one" "rc=$rc $out $(cat "$tmp/about.log")"
rc=0; out="$(PATH="$tmp/stub:$PATH" bash "$gt/scripts/notices/third-party-notices.sh" generate -p nope --out "$tmp/p.txt" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"-p nope is not a shipped program"* ]] && pass "-p of a program that isn't shipped is refused" || fail "-p nope" "rc=$rc $out"
rc=0; out="$(PATH="$tmp/stub:$PATH" bash "$gt/scripts/notices/third-party-notices.sh" generate -p one 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"-p needs --out"* ]] && pass "-p without --out is refused (never the placeholder's place by accident)" || fail "-p out" "rc=$rc $out"
mkdir -p "$gt/crates/k2-daemon" "$gt/crates/k2-node" "$gt/crates/k2-ptyd" "$gt/crates/k2-export" "$gt/crates/k2-deskd" "$gt/crates/k5-agent" "$gt/crates/k2-other"
for c in k2-daemon k2-node k2-ptyd k2-export k2-deskd k5-agent k2-other; do printf '[package]\nname = "%s"\n' "$c" > "$gt/crates/$c/Cargo.toml"; done
SH_ALL="crates/k2-daemon:k2-daemon crates/k2-node:k2-node crates/k2-ptyd:k2-ptyd crates/k2-export:k2-export crates/k2-deskd:k2-deskd crates/k5-agent:k5-agent crates/k2-other:k2-other"
rc=0; : > "$tmp/about.log"; out="$(STUB_SHIPPED="$SH_ALL" PATH="$tmp/stub:$PATH" bash "$gt/scripts/notices/third-party-notices.sh" generate -p k2-daemon -p k2-node --out "$tmp/p-part.txt" 2>&1)" || rc=$?
got="$(grep -o 'crates/[a-z0-9-]*/Cargo.toml' "$tmp/about.log" | sort | tr '\n' ' ')"
[ "$rc" = 0 ] && [ "$got" = "crates/k2-daemon/Cargo.toml crates/k2-deskd/Cargo.toml crates/k2-export/Cargo.toml crates/k2-node/Cargo.toml crates/k2-ptyd/Cargo.toml crates/k5-agent/Cargo.toml " ] \
    && pass "-p k2-daemon -p k2-node runs those two and the helpers k2-daemon embeds (ptyd, export, deskd, the pane), nothing else" || fail "-p partner set" "rc=$rc $out [$got]"
printf '# fixture\nK2_HELPERS_LINUX=("ptyd" "deskd")\nK2_HELPERS_MACOS=("ptyd" "export")\n' > "$gt/scripts/linux-ptyd-embed.sh"
rc=0; : > "$tmp/about.log"; out="$(STUB_SHIPPED="$SH_ALL" PATH="$tmp/stub:$PATH" bash "$gt/scripts/notices/third-party-notices.sh" generate -p k2-daemon --out "$tmp/p.txt" 2>&1)" || rc=$?
got="$(grep -o 'crates/[a-z0-9-]*/Cargo.toml' "$tmp/about.log" | sort | tr '\n' ' ')"
[ "$rc" = 0 ] && [ "$got" = "crates/k2-daemon/Cargo.toml crates/k2-deskd/Cargo.toml crates/k2-export/Cargo.toml crates/k2-ptyd/Cargo.toml " ] \
    && pass "-p k2-daemon takes the helpers of every platform: Linux's and macOS's, each once" || fail "-p helpers union" "rc=$rc $out [$got]"
# A tree without the named helpers: the embed functions alone.
printf '# fixture\nk2_ptyd_build_for_embed() {\n    :\n}\nk2_export_build_for_embed() { :; }\nk2_deskd_build_for_embed() {\n    :\n}\n' > "$gt/scripts/linux-ptyd-embed.sh"
rc=0; : > "$tmp/about.log"; out="$(STUB_SHIPPED="$SH_ALL" PATH="$tmp/stub:$PATH" bash "$gt/scripts/notices/third-party-notices.sh" generate -p k2-daemon --out "$tmp/p.txt" 2>&1)" || rc=$?
got="$(grep -o 'crates/[a-z0-9-]*/Cargo.toml' "$tmp/about.log" | sort | tr '\n' ' ' || true)"
[ "$rc" = 0 ] && [ "$got" = "crates/k2-daemon/Cargo.toml crates/k2-deskd/Cargo.toml crates/k2-export/Cargo.toml crates/k2-ptyd/Cargo.toml " ] \
    && pass "-p k2-daemon takes the helpers the embed functions name when there are no helper lists (no pane)" || fail "-p helpers from functions" "rc=$rc $out [$got]"
printf '# fixture\nK2_PTYD_EMBED=x\n' > "$gt/scripts/linux-ptyd-embed.sh"
rc=0; out="$(STUB_SHIPPED="$SH_ALL" PATH="$tmp/stub:$PATH" bash "$gt/scripts/notices/third-party-notices.sh" generate -p k2-daemon --out "$tmp/p.txt" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"names no helper the daemon embeds"* ]] && pass "a helper file that names no helper is refused" || fail "-p no helpers" "rc=$rc $out"
printf '# fixture\nK2_HELPERS_LINUX=("ptyd" "newhelper")\nK2_HELPERS_MACOS=("ptyd")\n' > "$gt/scripts/linux-ptyd-embed.sh"
rc=0; out="$(STUB_SHIPPED="$SH_ALL" PATH="$tmp/stub:$PATH" bash "$gt/scripts/notices/third-party-notices.sh" generate -p k2-daemon --out "$tmp/p.txt" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"k2-daemon embeds a helper 'newhelper'"* ]] && pass "a helper the daemon embeds that the notices don't know is refused" || fail "-p new helper" "rc=$rc $out"
printf '# fixture\nK2_HELPERS_LINUX=("ptyd" "export" "deskd" "pane")\nK2_HELPERS_MACOS=("ptyd" "export" "pane")\n' > "$gt/scripts/linux-ptyd-embed.sh"


echo "a build consumes the one list (use, check-tree) and the feature guard:"
G="$gt/scripts/notices/third-party-notices.sh"
python3 "$PY" placeholder > "$gt/resources/third-party-notices.txt"
lsum="$(python3 -c 'import hashlib,sys;print(hashlib.sha256(open(sys.argv[1],"rb").read()).hexdigest())' "$tmp/list.txt")"
rc=0; out="$(bash "$G" use "$tmp/list.txt" "$lsum" 2>&1)" || rc=$?
[ "$rc" = 0 ] && cmp -s "$tmp/list.txt" "$gt/resources/third-party-notices.txt" \
    && pass "use puts the release's list, by its sha256, in the placeholder's place" || fail "use" "rc=$rc $out"
python3 "$PY" placeholder > "$gt/resources/third-party-notices.txt"
rc=0; out="$(bash "$G" use "$tmp/list.txt" "$(printf '0%.0s' $(seq 64))" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"the release's list is 0000"* ]] && grep -q PLACEHOLDER "$gt/resources/third-party-notices.txt" \
    && pass "use refuses a list with another sha256, and changes nothing" || fail "use sha" "rc=$rc $out"
phsum="$(python3 -c 'import hashlib,sys;print(hashlib.sha256(open(sys.argv[1],"rb").read()).hexdigest())' "$tmp/ph.txt")"
rc=0; out="$(bash "$G" use "$tmp/ph.txt" "$phsum" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"is the placeholder"* ]] && pass "use refuses the placeholder, whatever its sha256" || fail "use placeholder" "rc=$rc $out"
rc=0; out="$(bash "$G" use "$tmp/nothere.txt" "$lsum" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"the release's list is missing"* ]] && pass "use refuses a missing list" || fail "use missing" "rc=$rc $out"
bash "$G" use "$tmp/list.txt" "$lsum" >/dev/null
mkdir -p "$tmp/built/usr/bin" "$tmp/built-old/usr/bin" "$tmp/built-none"
{ printf 'ELF'; cat "$tmp/list.z"; } > "$tmp/built/usr/bin/k2-daemon"
{ printf 'ELF'; cat "$tmp/list.z"; } > "$tmp/built/usr/bin/k5-cli"
printf 'ELF\n' > "$tmp/built/usr/bin/k2-daemon.sha256"
cp "$tmp/ph.z" "$tmp/built-old/usr/bin/k2-daemon"
rc=0; out="$(bash "$G" check-tree "$tmp/built" 2>&1)" || rc=$?
[ "$rc" = 0 ] && [[ "$out" == *"2 file(s) hold it"* ]] && pass "check-tree: every daemon and k5-cli in a package holds the list" || fail "check-tree" "rc=$rc $out"
rc=0; out="$(bash "$G" check-tree "$tmp/built-old" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"holds the placeholder marker"* ]] && pass "check-tree refuses a package with the placeholder" || fail "check-tree old" "rc=$rc $out"
rc=0; out="$(bash "$G" check-tree "$tmp/built-none" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"no k2-daemon, k2-node or k5-cli under"* ]] && pass "check-tree refuses a tree with nothing to check" || fail "check-tree none" "rc=$rc $out"
rc=0; out="$(bash "$SH" features-check 2>&1)" || rc=$?
[ "$rc" = 0 ] && pass "the real release build commands use default features" || fail "features-check" "rc=$rc $out"
ft="$tmp/feat"
for f in scripts/macos-daemon-helper-app.sh scripts/lib/build-binaries.sh scripts/ci/build-linux-bins.sh scripts/linux-ptyd-embed.sh \
    scripts/windows/build-nsis-release.ps1 scripts/package-daemon-deb.sh packaging/arch/PKGBUILD .github/workflows/daemon-binaries.yml \
    .github/workflows/app-linux.yml .github/workflows/arch-package.yml scripts/ci/build-linux-app.sh scripts/notices/third-party-notices.sh; do
    mkdir -p "$ft/$(dirname "$f")"; cp "$ROOT/$f" "$ft/$f"
done
printf '          cargo build --release \\\n            --features airgap -p k2-daemon\necho "never --features x"\n# --all-features\n' >> "$ft/.github/workflows/daemon-binaries.yml"
rc=0; out="$(bash "$ft/scripts/notices/third-party-notices.sh" features-check 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"daemon-binaries.yml:"*"--features airgap"* ]] && [[ "$out" != *"never --features x"* ]] \
    && pass "features-check refuses a build that turns a feature on (a continued line), not a comment or a message" || fail "features catch" "rc=$rc $out"
cp "$ROOT/.github/workflows/daemon-binaries.yml" "$ft/.github/workflows/daemon-binaries.yml"
printf 'APPIMAGE_EXTRACT_AND_RUN=1 cargo build --release -F airgap -p k2-daemon\n' >> "$ft/scripts/ci/build-linux-app.sh"
printf 'cargo build -rF=airgap -p k2-node\ncargo build --release -Fairgap -p k2-ptyd\ngrep -F -- "$want" list.txt\nRemove-Item -LiteralPath $p -Force\n$cargo = (Select-String -Path Cargo.toml -Pattern v | Select-Object -First 1)\n' >> "$ft/scripts/package-daemon-deb.sh"
rc=0; out="$(bash "$ft/scripts/notices/third-party-notices.sh" features-check 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"build-linux-app.sh:"*"cargo build --release -F airgap"* ]] && [[ "$out" == *"package-daemon-deb.sh:"*"cargo build -rF=airgap"* ]] \
    && [[ "$out" == *"package-daemon-deb.sh:"*"cargo build --release -Fairgap"* ]] \
    && [[ "$out" != *"grep -F"* ]] && [[ "$out" != *"-Force"* ]] && [[ "$out" != *"-First"* ]] \
    && pass "features-check reads the compute Linux app build, and refuses cargo's short -F (alone, after -r, or with the feature attached), not grep -F, -Force or -First" || fail "features short -F" "rc=$rc $out"
cp "$ROOT/scripts/ci/build-linux-app.sh" "$ROOT/scripts/package-daemon-deb.sh" "$tmp/"
cp "$tmp/build-linux-app.sh" "$ft/scripts/ci/build-linux-app.sh"; cp "$tmp/package-daemon-deb.sh" "$ft/scripts/package-daemon-deb.sh"
rc=0; out="$(bash "$ft/scripts/notices/third-party-notices.sh" features-check 2>&1)" || rc=$?
[ "$rc" = 0 ] && [[ "$out" == *"11 release build files"* ]] && pass "the fixture's build files, put back, pass (11 read)" || fail "features fixture back" "rc=$rc $out"

echo "the mode switch (scripts/notices/mode) and a build's notices step:"
[ "$(bash "$SH" mode)" = generate ] && pass "the tree's mode is generate (Option S)" || fail "mode" "$(bash "$SH" mode 2>&1)"
printf 'feed\n' > "$gt/scripts/notices/mode"
python3 "$PY" placeholder > "$gt/resources/third-party-notices.txt"
rc=0; out="$(BUILD_NOTICES="$tmp/list.txt" BUILD_NOTICES_SHA256="$lsum" bash "$G" build "$tmp/tools-x" 2>/dev/null)" || rc=$?
[ "$rc" = 0 ] && [ "$out" = given ] && cmp -s "$tmp/list.txt" "$gt/resources/third-party-notices.txt" \
    && pass "feed: a build takes the fed list by its sha256" || fail "feed build" "rc=$rc $out"
python3 "$PY" placeholder > "$gt/resources/third-party-notices.txt"
rc=0; out="$(bash "$G" build "$tmp/tools-x" 2>/dev/null)" || rc=$?
[ "$rc" = 0 ] && [ "$out" = none ] && grep -q PLACEHOLDER "$gt/resources/third-party-notices.txt" \
    && pass "feed with nothing fed: the build says none and keeps the placeholder" || fail "feed none" "rc=$rc $out"
printf 'generate\n' > "$gt/scripts/notices/mode"
rc=0; out="$(PATH="$tmp/stub:$PATH" bash "$G" build "$tmp/tools-gen" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"sha256 mismatch"* ]] \
    && pass "generate: a build installs the pinned cargo-about first (a wrong download stops it)" || fail "generate build" "rc=$rc $out"
printf 'feed\n' > "$gt/scripts/notices/mode"
rc=0; out="$(bash "$G" release-mode 0 0 2>&1)" || rc=$?
[ "$rc" = 0 ] && [ "$out" = feed ] && pass "release-mode: feed runs with no hold and the plain upload" || fail "release-mode feed" "rc=$rc $out"
rc=0; out="$(bash "$G" release-mode 1 0 2>&1)" || rc=$?
[ "$rc" = 1 ] && [ "$(printf '%s\n' "$out" | wc -l | tr -d ' ')" = 1 ] && [[ "$out" == *"held release (K2_RELEASE_HOLD=1)"* ]] && [[ "$out" == *"scripts/notices/mode to generate"* ]] \
    && pass "release-mode: feed with a held release is refused in one line saying how" || fail "release-mode feed held" "rc=$rc $out"
rc=0; out="$(bash "$G" release-mode 0 1 2>&1)" || rc=$?
[ "$rc" = 1 ] && [ "$(printf '%s\n' "$out" | wc -l | tr -d ' ')" = 1 ] && [[ "$out" == *"K2_RELEASE_UPLOAD_PARALLEL=0"* ]] \
    && pass "release-mode: feed with the parallel upload is refused in one line saying how" || fail "release-mode feed parallel" "rc=$rc $out"
printf 'generate\n' > "$gt/scripts/notices/mode"
rc=0; out="$(bash "$G" release-mode 1 1 2>&1)" || rc=$?
[ "$rc" = 0 ] && [ "$out" = generate ] && pass "release-mode: generate runs with the hold and the parallel upload" || fail "release-mode generate" "rc=$rc $out"
printf 'maybe\n' > "$gt/scripts/notices/mode"
rc=0; out="$(bash "$G" mode 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"is generate or feed"* ]] && pass "any other mode is refused" || fail "bad mode" "rc=$rc $out"
printf 'generate\n' > "$gt/scripts/notices/mode"

echo "the npm half (Vite's module IDs, bun.lock, rulings, shiki):"
nm="$fx/node_modules"
mkpkg() { # name version license [LICENSE text]
    mkdir -p "$nm/$1/dist"
    printf '{"name": "%s", "version": "%s", "license": "%s", "repository": "github:example/%s"}\n' "$1" "$2" "$3" "${1##*/}" > "$nm/$1/package.json"
    printf 'export default 1\n' > "$nm/$1/dist/index.js"
    if [ $# -ge 4 ]; then printf '%s\n' "$4" > "$nm/$1/LICENSE"; fi
}
mkpkg leftpad 1.3.0 MIT "MIT License

Copyright (c) 2016 The Leftpad Authors"
mkpkg dompurify 3.4.17 "(MPL-2.0 OR Apache-2.0)" "DOMPurify is dual licensed: Apache-2.0 or MPL-2.0
Apache License
Version 2.0, January 2004"
mkpkg @scope/nolic 0.1.0 MIT
mkpkg lightningcss 1.30.0 MPL-2.0 "Mozilla Public License Version 2.0"
mkpkg gplpkg 2.0.0 GPL-3.0-only "GNU GENERAL PUBLIC LICENSE"
mkpkg @shikijs/langs 4.0.2 MIT "MIT License shiki"
printf 'export default []\n' > "$nm/@shikijs/langs/dist/abap.mjs"
printf 'export default []\n' > "$nm/@shikijs/langs/dist/ada.mjs"
cat > "$fx/bun.lock" <<'EOF'
{
  "lockfileVersion": 1,
  "packages": {
    "leftpad": ["leftpad@1.3.0", "", {}, "sha512-x"],
    "dompurify": ["dompurify@3.4.17", "", {}, "sha512-x"],
    "@scope/nolic": ["@scope/nolic@0.1.0", "", {}, "sha512-x"],
    "lightningcss": ["lightningcss@1.30.0", "", {}, "sha512-x"],
    "gplpkg": ["gplpkg@2.0.0", "", {}, "sha512-x"],
    "@shikijs/langs": ["@shikijs/langs@4.0.2", "", {}, "sha512-x"],
  }
}
EOF
cat > "$fx/scripts/notices/npm.toml" <<'EOF'
build_only = ["lightningcss"]
[[ruling]]
package = "dompurify"
license = "Apache-2.0"
signed_off = "a test ruling"
shown = "Apache-2.0 OR MPL-2.0 (used under Apache-2.0)"
[[hand]]
name = "prebuilt"
version = "1.0.0"
license = "MIT"
link = "https://example.test/prebuilt"
licence_files = ["vendor-js/prebuilt.LICENSE.txt"]
note = "vendor-js/prebuilt.min.js, by hand"
[shiki.grammars]
package = "tm-grammars"
version = "1.31.6"
EOF
mkdir -p "$fx/vendor-js"
printf 'MIT License\n\nCopyright (c) Prebuilt\n' > "$fx/vendor-js/prebuilt.LICENSE.txt"
tg="$fx/clarify/npm__tm-grammars@1.31.6"; mkdir -p "$tg"
cat > "$tg/package__index.js" <<'EOF'
export const grammars = [
  {
    license: 'MIT',
    name: 'abap',
    source: 'https://example.test/abap',
  },
  {
    license: 'GPL-3.0',
    name: 'ada',
    source: 'https://example.test/ada',
  },
]
EOF
printf 'THIRD-PARTY SOFTWARE NOTICES\n=====\nFiles:   abap.json\nLicense: x\nSPDX:    MIT\n-----\nABAP grammar MIT text\n=====\nFiles:   ada.json\nSPDX:    GPL-3.0\n-----\nAda grammar GPL text\n' > "$tg/package__NOTICE"
ns="$fx/clarify/npm__@scope__nolic@0.1.0"; mkdir -p "$ns"
printf 'MIT License\n\nCopyright (c) Nolic upstream\n' > "$ns/LICENSE"
nsum="$(python3 -c 'import hashlib,sys;print(hashlib.sha256(open(sys.argv[1],"rb").read()).hexdigest())' "$ns/LICENSE")"
for d in "$tg"; do :; done
printf 'crate = "tm-grammars"\nversion = "1.31.6"\nrepository = "npm:tm-grammars"\ncommit = "1.31.6"\n' > "$tg/SOURCE.toml"
printf 'crate = "@scope/nolic"\nversion = "0.1.0"\nrepository = "https://github.com/example/nolic"\ncommit = "abcdef0123456789abcdef0123456789abcdef01"\n\n[[file]]\nupstream_path = "LICENSE"\nstored = "LICENSE"\nsha256 = "%s"\n' "$nsum" > "$ns/SOURCE.toml"
mods() { # out.json module...
    local out="$1"; shift
    python3 - "$out" "$@" <<'PY'
import json, sys
json.dump({"config": "vite.config.ts", "chunks": 1, "modules": sys.argv[2:], "manifest": {"index.html": {"file": "x.js"}}}, open(sys.argv[1], "w"))
PY
}
mods "$tmp/m-desk.json" "$nm/leftpad/dist/index.js" "$nm/dompurify/dist/index.js" "$nm/@scope/nolic/dist/index.js" \
    "$nm/@shikijs/langs/dist/abap.mjs" "$fx/src/renderer/main.tsx" "$fx/vendor/kit/client/x.ts"
mods "$tmp/m-web.json" "$nm/leftpad/dist/index.js"
nmerge() { merge "$@" ; }
rc=0; out="$(merge "$tmp/npm.txt" --npm desktop="$tmp/m-desk.json" --npm web="$tmp/m-web.json" prog-a="$tmp/a.json" prog-b="$tmp/b.json" 2>&1)" || rc=$?
nlist="$(cat "$tmp/npm.txt" 2>/dev/null || true)"; nrep="$(cat "$tmp/npm.txt.report" 2>/dev/null || true)"
[ "$rc" = 0 ] && pass "the npm half merges into the one list" || fail "npm merge" "rc=$rc $out"
[[ "$nlist" == *"6. The app's JavaScript (its web interface)"* ]] && [[ "$nlist" == *"leftpad 1.3.0  MIT  https://github.com/example/leftpad  [desktop+web]"* ]] \
    && pass "each package once, with its licence, link and the builds that bundle it" || fail "npm list" "$nlist"
grep -q '^dompurify 3.4.17  Apache-2.0 OR MPL-2.0 (used under Apache-2.0)  ' "$tmp/npm.txt" && grep -q 'dompurify 3.4.17: (MPL-2.0 OR Apache-2.0) -> Apache-2.0 (a test ruling)' <<<"$nrep" \
    && pass "a ruling sets the licence (DOMPurify under Apache-2.0), its column reads as the ruling words it, and the report says so" || fail "ruling" "$nrep $(grep -n '^dompurify' "$tmp/npm.txt")"
[[ "$nlist" == *"DOMPurify is dual licensed"* ]] && pass "a combined file that carries the taken licence stays" || fail "dompurify file" "$nlist"
[[ "$nlist" == *"Copyright (c) 2016 The Leftpad Authors"* ]] && pass "a package's licence file is in verbatim" || fail "leftpad file" "$nlist"
[[ "$nlist" == *"@scope/nolic 0.1.0"*"licence files from https://github.com/example/nolic at abcdef01"* ]] && [[ "$nlist" == *"Copyright (c) Nolic upstream"* ]] \
    && pass "a package that ships no licence file gets its checked-in upstream one" || fail "npm clarify" "$nlist"
[[ "$nlist" == *"prebuilt 1.0.0  MIT  https://example.test/prebuilt"*"vendor-js/prebuilt.min.js, by hand"* ]] && [[ "$nlist" == *"Copyright (c) Prebuilt"* ]] \
    && pass "a hand entry (the prebuilt Mermaid's kind) with its licence file" || fail "hand" "$nlist"
[[ "$nlist" == *"three 0.186.0  MIT"*"[desktop]"* ]] && [[ "$nlist" != *"k2-help 1.0.1"* ]] \
    && pass "the Zen widget library's third-party libraries, not our own" || fail "zen" "$nlist"
[[ "$nlist" == *"grammar abap  MIT  https://example.test/abap"* ]] && [[ "$nlist" == *"ABAP grammar MIT text"* ]] && [[ "$nlist" != *"Ada grammar"* ]] \
    && pass "every bundled shiki grammar with its licence and its NOTICE text, and no other" || fail "shiki" "$nlist"
grep -q '"vendor/kit/client/x.ts"' <<<"$nrep" && pass "modules outside node_modules and src/ are named in the report" || fail "outside" "$nrep"
nref() { # name want module...
    local name="$1" want="$2" rc=0 out; shift 2
    mods "$tmp/m-bad.json" "$@"
    out="$(merge "$tmp/npm-bad.txt" --npm desktop="$tmp/m-bad.json" prog-a="$tmp/a.json" prog-b="$tmp/b.json" 2>&1)" || rc=$?
    [ "$rc" = 1 ] && [[ "$out" == *"$want"* ]] && [ ! -e "$tmp/npm-bad.txt" ] && pass "$name refused" || fail "$name" "rc=$rc $out"
}
nref "a build-time-only package in the bundle" "lightningcss 1.30.0: scripts/notices/npm.toml says it is build-time only" "$nm/lightningcss/dist/index.js"
nref "a licence off the allowlist" "gplpkg 2.0.0: 'GPL-3.0-only' is not met" "$nm/gplpkg/dist/index.js"
nref "a shiki grammar that isn't permissive (it stops)" "shiki lang ada: GPL-3.0 (https://example.test/ada): not permissive, stop: needs a licence ruling" "$nm/@shikijs/langs/dist/ada.mjs"
sed -i.bak '/"leftpad": /d' "$fx/bun.lock"
nref "a package bun.lock does not pin" "leftpad 1.3.0: the build bundles it, but bun.lock does not pin leftpad@1.3.0" "$nm/leftpad/dist/index.js"
mv "$fx/bun.lock.bak" "$fx/bun.lock"
rc=0; out="$(K2_NOTICES_ALLOW_SHIKI_STOP=1 merge "$tmp/npm-sh.txt" --npm desktop="$tmp/m-bad.json" prog-a="$tmp/a.json" prog-b="$tmp/b.json" 2>&1)" || rc=$?
mods "$tmp/m-sh.json" "$nm/@shikijs/langs/dist/ada.mjs"
rc=0; out="$(K2_NOTICES_ALLOW_SHIKI_STOP=1 merge "$tmp/npm-sh.txt" --npm desktop="$tmp/m-sh.json" prog-a="$tmp/a.json" prog-b="$tmp/b.json" 2>&1)" || rc=$?
[ "$rc" = 0 ] && grep -q 'shiki lang ada: GPL-3.0' "$tmp/npm-sh.txt.report" \
    && pass "with the allowance the stopped grammar is written and reported" || fail "shiki allow" "rc=$rc $out"
python3 -c "
import sys; sys.path.insert(0, '$ROOT/scripts/notices'); import npm_notices as n
a = {'MIT', 'Apache-2.0', 'BSD-3-Clause', 'Apache-2.0 WITH LLVM-exception'}
cases = [('MIT', True), ('(MIT OR GPL-3.0)', True), ('MIT AND GPL-3.0', False), ('(MIT AND BSD-3-Clause) OR GPL-2.0', True),
         ('Apache-2.0 WITH LLVM-exception', True), ('BSD', False), ('', False), ('MIT OR', False)]
bad = [(e, w) for e, w in cases if n.spdx_ok(e, a) != w]
sys.exit(1 if bad else 0)" && pass "the SPDX check: OR needs one side, AND both, a bare name fails" || fail "spdx" "a case failed"

echo "shiki: resolved upstream licences and the left-out list:"
printf 'export default []\n' > "$nm/@shikijs/langs/dist/zed.mjs"
cat >> "$tg/package__index.js" <<'EOF'
export const more = [
  {
    name: 'zed',
    source: 'https://example.test/zed',
  },
]
EOF
zc="$fx/clarify/shiki__zed@0123456789ab"; mkdir -p "$zc"
printf 'MIT License\n\nCopyright (c) Zed Grammar Authors\n' > "$zc/LICENSE"
zsum="$(python3 -c 'import hashlib,sys;print(hashlib.sha256(open(sys.argv[1],"rb").read()).hexdigest())' "$zc/LICENSE")"
printf 'crate = "shiki-grammar-zed"\nversion = "x"\nrepository = "https://example.test/zed"\ncommit = "0123456789abcdef0123456789abcdef01234567"\n\n[[file]]\nupstream_path = "LICENSE"\nstored = "LICENSE"\nsha256 = "%s"\n' "$zsum" > "$zc/SOURCE.toml"
printf '[[resolved]]\nkind = "grammar"\nname = "zed"\nlicense = "MIT"\nrepository = "https://example.test/zed"\ncommit = "0123456789abcdef0123456789abcdef01234567"\nread_from = "LICENSE"\nclarify = "shiki__zed@0123456789ab"\n' > "$fx/scripts/notices/shiki-resolved.toml"
printf '# a comment\nshiki lang ada: GPL-3.0 (https://example.test/ada): dropped: GPL-3.0\n' > "$fx/scripts/notices/shiki-excluded.txt"
mods "$tmp/m-z.json" "$nm/@shikijs/langs/dist/zed.mjs" "$nm/@shikijs/langs/dist/abap.mjs"
rc=0; out="$(merge "$tmp/z.txt" --npm desktop="$tmp/m-z.json" prog-a="$tmp/a.json" prog-b="$tmp/b.json" 2>&1)" || rc=$?
[ "$rc" = 0 ] && grep -q '  grammar zed  MIT  https://example.test/zed at 0123456789abcdef0123456789abcdef01234567 (LICENSE)' "$tmp/z.txt" \
    && grep -q 'Copyright (c) Zed Grammar Authors' "$tmp/z.txt" \
    && pass "a grammar tm-grammars records no licence for passes with its resolved upstream licence and text" || fail "resolved" "rc=$rc $out"
mods "$tmp/m-ada.json" "$nm/@shikijs/langs/dist/ada.mjs"
rc=0; out="$(merge "$tmp/ada.txt" --npm desktop="$tmp/m-ada.json" prog-a="$tmp/a.json" prog-b="$tmp/b.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"shiki lang ada: the Vite module graph has it, but scripts/notices/shiki-excluded.txt leaves it out (dropped: GPL-3.0)"* ]] \
    && pass "a left-out grammar in the Vite module graph fails the gate" || fail "left out" "rc=$rc $out"
rc=0; out="$(K2_NOTICES_ALLOW_SHIKI_STOP=1 merge "$tmp/ada2.txt" --npm desktop="$tmp/m-ada.json" prog-a="$tmp/a.json" prog-b="$tmp/b.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"leaves it out"* ]] && pass "no allowance lets a left-out grammar through" || fail "left out allowance" "rc=$rc $out"
rc=0; out="$(merge "$tmp/abap.txt" --npm desktop="$tmp/m-z.json" prog-a="$tmp/a.json" prog-b="$tmp/b.json" 2>&1)" || rc=$?
grep -q '"grammar ada: dropped (GPL-3.0)"' "$tmp/abap.txt.report" && grep -q '"grammar ada"' "$tmp/abap.txt.report" \
    && pass "the report names the left-out set, and which of it the build doesn't bundle" || fail "left-out report" "$(cat "$tmp/abap.txt.report" 2>/dev/null | head -5)"
echo "shiki: the settled licences (one recorded interpretation, the authors-only rule, a row's note):"
# resolved <name> <licence> <repository> <commit> <stored file> <extra toml lines>: one more [[resolved]]
# entry, its file checked in under clarify/ with its sha256.
resolved() {
    local name="$1" lic="$2" repo="$3" commit="$4" file="$5" extra="${6:-}" cd sum
    cd="$fx/clarify/shiki__$name@${commit:0:12}"; mkdir -p "$cd"
    printf 'upstream %s text for %s\n' "$file" "$name" > "$cd/$file"
    sum="$(python3 -c 'import hashlib,sys;print(hashlib.sha256(open(sys.argv[1],"rb").read()).hexdigest())' "$cd/$file")"
    printf 'crate = "shiki-grammar-%s"\nversion = "%s"\nrepository = "%s"\ncommit = "%s"\n\n[[file]]\nupstream_path = "%s"\nstored = "%s"\nsha256 = "%s"\n' \
        "$name" "$commit" "$repo" "$commit" "$file" "$file" "$sum" > "$cd/SOURCE.toml"
    printf '\n[[resolved]]\nkind = "grammar"\nname = "%s"\nlicense = "%s"\nrepository = "%s"\ncommit = "%s"\nread_from = "%s"\nclarify = "shiki__%s@%s"\n%b' \
        "$name" "$lic" "$repo" "$commit" "$file" "$name" "${commit:0:12}" "$extra" >> "$fx/scripts/notices/shiki-resolved.toml"
    printf 'export default []\n' > "$nm/@shikijs/langs/dist/$name.mjs"
}
: > "$fx/scripts/notices/shiki-resolved.toml"
apache_commit=1fdb47b6fe2cea20cfedbc522bff3ff1ed656c07
resolved apache BSD-2-Clause-Views https://github.com/colinta/ApacheConf.tmLanguage "$apache_commit" LICENSE
mods "$tmp/m-ap.json" "$nm/@shikijs/langs/dist/apache.mjs"
rc=0; out="$(merge "$tmp/ap.txt" --npm desktop="$tmp/m-ap.json" prog-a="$tmp/a.json" prog-b="$tmp/b.json" 2>&1)" || rc=$?
[ "$rc" = 0 ] && grep -q "  grammar apache  BSD-2-Clause-Views  https://github.com/colinta/ApacheConf.tmLanguage at $apache_commit (LICENSE)" "$tmp/ap.txt" \
    && grep -q 'upstream LICENSE text for apache' "$tmp/ap.txt" \
    && grep -q "\"grammar apache: BSD-2-Clause-Views at $apache_commit\"" "$tmp/ap.txt.report" \
    && pass "apache's BSD-2-Clause-Views at its pinned commit passes: a recorded interpretation, reported" || fail "interpretation" "rc=$rc $out"
grep -q 'BSD-2-Clause-Views' "$ROOT/deny.toml" && fail "deny.toml" "BSD-2-Clause-Views is on the allowlist" \
    || pass "the interpretation is not an allowlist entry: deny.toml has no BSD-2-Clause-Views"
: > "$fx/scripts/notices/shiki-resolved.toml"
resolved apache BSD-2-Clause-Views https://github.com/colinta/ApacheConf.tmLanguage 0000000000000000000000000000000000000000 LICENSE
rc=0; out="$(merge "$tmp/ap2.txt" --npm desktop="$tmp/m-ap.json" prog-a="$tmp/a.json" prog-b="$tmp/b.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"shiki lang apache: BSD-2-Clause-Views"*"not permissive, stop: needs a licence ruling"* ]] \
    && pass "the interpretation is pinned to apache's commit: another commit stops" || fail "interpretation pin" "rc=$rc $out"
: > "$fx/scripts/notices/shiki-resolved.toml"
resolved wolf BSD-2-Clause-Views https://example.test/wolf 0123456789abcdef0123456789abcdef01234567 LICENSE
mods "$tmp/m-wolf.json" "$nm/@shikijs/langs/dist/wolf.mjs"
rc=0; out="$(merge "$tmp/wolf.txt" --npm desktop="$tmp/m-wolf.json" prog-a="$tmp/a.json" prog-b="$tmp/b.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"shiki lang wolf: BSD-2-Clause-Views"*"not permissive, stop: needs a licence ruling"* ]] \
    && pass "any other grammar under BSD-2-Clause-Views still stops" || fail "interpretation scope" "rc=$rc $out"
: > "$fx/scripts/notices/shiki-resolved.toml"
resolved yak MIT https://example.test/yak-fork 89abcdef0123456789abcdef0123456789abcdef package.json \
    'authors_only = "yak-grammar"\nforked_from = "https://example.test/yak"\n'
resolved owl MIT https://example.test/owl 456789abcdef0123456789abcdef0123456789ab LICENSE \
    'list_note = "its package.json says Apache-2.0; listed under its LICENSE file (MIT)"\n'
mods "$tmp/m-yak.json" "$nm/@shikijs/langs/dist/yak.mjs" "$nm/@shikijs/langs/dist/owl.mjs"
rc=0; out="$(merge "$tmp/yak.txt" --npm desktop="$tmp/m-yak.json" prog-a="$tmp/a.json" prog-b="$tmp/b.json" 2>&1)" || rc=$?
yak="$(python3 -c '
import sys
t = open(sys.argv[1]).read()
i = t.index("From yak (grammar): MIT, named only in package.json at 89abcdef0123456789abcdef0123456789abcdef:")
import re
j = re.compile(r"^(-{8,}|={8,}|END OF THIRD-PARTY NOTICES)$", re.M).search(t, i)
print(t[i:j.start()].rstrip("\n"))' "$tmp/yak.txt" 2>/dev/null || true)"
want="From yak (grammar): MIT, named only in package.json at 89abcdef0123456789abcdef0123456789abcdef:
https://example.test/yak-fork
Forked from https://example.test/yak

MIT License

Copyright (c) the yak-grammar contributors

The standard text."
[ "$rc" = 0 ] && [ "$yak" = "$want" ] && pass "the authors-only rule: the contributors' line, the link, the fork's origin and the full MIT text" \
    || fail "authors only" "rc=$rc $out [$yak]"
[ -s "$tmp/yak.txt" ] && ! grep -q 'upstream package.json text for yak' "$tmp/yak.txt" \
    && pass "the metadata file stays the evidence in the tree, not text in the list" || fail "authors only evidence" "no list, or the metadata file was printed"
grep -q -x '  grammar owl  MIT  https://example.test/owl at 456789abcdef0123456789abcdef0123456789ab (LICENSE)' "$tmp/yak.txt" \
    && grep -A1 -x '  grammar owl .*' "$tmp/yak.txt" | grep -q -x '      its package.json says Apache-2.0; listed under its LICENSE file (MIT)' \
    && pass "a row's note is printed under it (apex: its package.json says MIT)" || fail "list note" "$(grep -A1 'grammar owl' "$tmp/yak.txt")"
rm "$fx/clarify/shiki__yak@89abcdef0123/package.json"
rc=0; out="$(merge "$tmp/yak2.txt" --npm desktop="$tmp/m-yak.json" prog-a="$tmp/a.json" prog-b="$tmp/b.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"shiki grammar yak:"* ]] && pass "an authors-only grammar whose evidence is gone fails the gate" || fail "authors only evidence gone" "rc=$rc $out"
: > "$fx/scripts/notices/shiki-resolved.toml"
resolved yak ISC https://example.test/yak 89abcdef0123456789abcdef0123456789abcdef package.json 'authors_only = "yak-grammar"\n'
rc=0; out="$(merge "$tmp/yak3.txt" --npm desktop="$tmp/m-yak.json" prog-a="$tmp/a.json" prog-b="$tmp/b.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"shiki grammar yak: the authors-only rule is written for MIT, not ISC"* ]] \
    && pass "the authors-only rule refuses a licence it is not written for" || fail "authors only licence" "rc=$rc $out"
rm -f "$nm/@shikijs/langs/dist/"{apache,wolf,yak,owl}.mjs

echo "shiki: the grammars accepted by name, each at its one commit and licence:"
hcl_commit=2ec7cd10c9d6134e836bf85eb0f5aa010512bff4
: > "$fx/scripts/notices/shiki-resolved.toml"
resolved hcl MPL-2.0 https://github.com/hashicorp/syntax "$hcl_commit" LICENSE
mods "$tmp/m-hcl.json" "$nm/@shikijs/langs/dist/hcl.mjs"
rc=0; out="$(merge "$tmp/hcl.txt" --npm desktop="$tmp/m-hcl.json" prog-a="$tmp/a.json" prog-b="$tmp/b.json" 2>&1)" || rc=$?
[ "$rc" = 0 ] && grep -q "  grammar hcl  MPL-2.0  https://github.com/hashicorp/syntax at $hcl_commit (LICENSE)" "$tmp/hcl.txt" \
    && grep -q 'upstream LICENSE text for hcl' "$tmp/hcl.txt" \
    && grep -q "\"grammar hcl: MPL-2.0 at $hcl_commit\"" "$tmp/hcl.txt.report" \
    && pass "hcl's MPL-2.0 at its pinned commit passes, its text in the list, reported as accepted" || fail "accepted" "rc=$rc $out"
python3 -c 'import sys,tomllib;sys.exit("MPL-2.0" in tomllib.load(open(sys.argv[1],"rb"))["licenses"]["allow"])' "$ROOT/deny.toml" \
    && pass "the acceptance is not an allowlist entry: deny.toml's allow has no MPL-2.0" || fail "deny.toml" "MPL-2.0 is on the allowlist"
: > "$fx/scripts/notices/shiki-resolved.toml"
resolved hcl MPL-2.0 https://github.com/hashicorp/syntax 0000000000000000000000000000000000000000 LICENSE
rc=0; out="$(merge "$tmp/hcl2.txt" --npm desktop="$tmp/m-hcl.json" prog-a="$tmp/a.json" prog-b="$tmp/b.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"shiki lang hcl: MPL-2.0"*"not permissive, stop: needs a licence ruling"* ]] \
    && pass "the acceptance is pinned to hcl's commit: another commit stops" || fail "accepted pin" "rc=$rc $out"
: > "$fx/scripts/notices/shiki-resolved.toml"
resolved wolf MPL-2.0 https://example.test/wolf 0123456789abcdef0123456789abcdef01234567 LICENSE
resolved toml MIT https://github.com/textmate/toml.tmbundle e82b64c1e86396220786846201e9aa3f0a2d9ca2 LICENSE
mods "$tmp/m-mpl.json" "$nm/@shikijs/langs/dist/wolf.mjs" "$nm/@shikijs/langs/dist/toml.mjs"
rc=0; out="$(merge "$tmp/mpl.txt" --npm desktop="$tmp/m-mpl.json" prog-a="$tmp/a.json" prog-b="$tmp/b.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"shiki lang wolf: MPL-2.0"*"not permissive, stop: needs a licence ruling"* ]] && [[ "$out" != *"shiki lang toml"* ]] \
    && pass "any other grammar under MPL-2.0 still stops" || fail "accepted scope" "rc=$rc $out"
# A TextMate bundle: its README's License section, stored byte for byte, titled as that section.
: > "$fx/scripts/notices/shiki-resolved.toml"
tm_commit=e82b64c1e86396220786846201e9aa3f0a2d9ca2
cd_tm="$fx/clarify/shiki__toml@${tm_commit:0:12}"; mkdir -p "$cd_tm"
printf '# License\n\nthe grant text for toml' > "$cd_tm/LICENSE-section"
sum="$(python3 -c 'import hashlib,sys;print(hashlib.sha256(open(sys.argv[1],"rb").read()).hexdigest())' "$cd_tm/LICENSE-section")"
printf 'crate = "shiki-grammar-toml"\nversion = "%s"\nrepository = "https://github.com/textmate/toml.tmbundle"\ncommit = "%s"\n\n[[file]]\nupstream_path = "README.mdown"\nsection = "# License"\nstored = "LICENSE-section"\nsha256 = "%s"\n' \
    "$tm_commit" "$tm_commit" "$sum" > "$cd_tm/SOURCE.toml"
printf '[[resolved]]\nkind = "grammar"\nname = "toml"\nlicense = "LicenseRef-TextMate-bundle-grant"\nrepository = "https://github.com/textmate/toml.tmbundle"\ncommit = "%s"\nread_from = "README.mdown"\nclarify = "shiki__toml@%s"\n' \
    "$tm_commit" "${tm_commit:0:12}" > "$fx/scripts/notices/shiki-resolved.toml"
mods "$tmp/m-tm.json" "$nm/@shikijs/langs/dist/toml.mjs"
rc=0; out="$(merge "$tmp/tm.txt" --npm desktop="$tmp/m-tm.json" prog-a="$tmp/a.json" prog-b="$tmp/b.json" 2>&1)" || rc=$?
[ "$rc" = 0 ] && grep -q "  grammar toml  LicenseRef-TextMate-bundle-grant  https://github.com/textmate/toml.tmbundle at $tm_commit (README.mdown)" "$tmp/tm.txt" \
    && grep -q "toml (grammar): README.mdown, its License section, at $tm_commit" "$tmp/tm.txt" && grep -q 'the grant text for toml' "$tmp/tm.txt" \
    && pass "toml's TextMate grant passes, its README's License section in the list under that title" || fail "textmate" "rc=$rc $out"
printf 'x' >> "$cd_tm/LICENSE-section"
rc=0; out="$(merge "$tmp/tm2.txt" --npm desktop="$tmp/m-tm.json" prog-a="$tmp/a.json" prog-b="$tmp/b.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"shiki grammar toml:"*"does not match its sha256"* ]] \
    && pass "a stored section that doesn't match its sha256 fails the gate" || fail "textmate sha" "rc=$rc $out"
rm -f "$nm/@shikijs/langs/dist/"{hcl,wolf,toml}.mjs

echo "shiki: the real tree's resolved and left-out lists:"
rc=0; out="$(python3 - "$ROOT" <<'PY' 2>&1
import hashlib, pathlib, sys, tomllib
root = pathlib.Path(sys.argv[1])
sys.path.insert(0, str(root / "scripts/notices"))
import npm_notices as M
allow = tomllib.loads((root / "deny.toml").read_text())["licenses"]["allow"]
resolved = tomllib.loads((root / "scripts/notices/shiki-resolved.toml").read_text())["resolved"]
left = M.parse_excluded(root / "scripts/notices/shiki-excluded.txt")
errs = []
for r in resolved:
    key = (r["kind"], r["name"], r["repository"], r["commit"], r["license"])
    if not (M.spdx_ok(r["license"], allow) or key in M.SHIKI_INTERPRETATIONS or key in M.SHIKI_OWNER_ACCEPTED):
        errs.append(f"{r['name']}: {r['license']} at {r['commit']} is neither allowed nor recorded")
    cd = root / "scripts/notices/clarify" / r["clarify"]
    for f in tomllib.loads((cd / "SOURCE.toml").read_text())["file"]:
        if hashlib.sha256((cd / f["stored"]).read_bytes()).hexdigest() != f["sha256"]:
            errs.append(f"{r['name']}: {f['stored']} does not match its sha256")
names = {r["name"] for r in resolved}
for (_, name, repo, commit, lic) in M.SHIKI_OWNER_ACCEPTED:
    if not any(r["name"] == name and r["repository"] == repo and r["commit"] == commit and r["license"] == lic for r in resolved):
        errs.append(f"{name}: accepted, but no resolved entry at {commit} under {lic}")
both = names & {n for (_, n) in left}
if both: errs.append(f"both resolved and left out: {sorted(both)}")
if len(M.SHIKI_OWNER_ACCEPTED) != 11 or len(left) != 9:
    errs.append(f"{len(M.SHIKI_OWNER_ACCEPTED)} accepted and {len(left)} left out, not 11 and 9")
for e in errs: print(e)
print(f"{len(resolved)} resolved, {len(M.SHIKI_OWNER_ACCEPTED)} of them accepted by name, {len(left)} left out")
sys.exit(1 if errs else 0)
PY
)" || rc=$?
[ "$rc" = 0 ] && pass "every resolved grammar is allowed or recorded, its texts match their sha256s, the 11 accepted and the 9 left out ($out)" \
    || fail "real tree" "rc=$rc $out"

rm -f "$fx/scripts/notices/shiki-resolved.toml" "$fx/scripts/notices/shiki-excluded.txt"

echo "our internal words never in our own text; a licence's own words stay; only what ships is listed:"
mods "$tmp/m-ada3.json" "$nm/@shikijs/langs/dist/abap.mjs"
printf '# a comment\nshiki lang ada: GPL-3.0 (https://example.test/ada): pending a licence ruling: GPL-3.0\n' > "$fx/scripts/notices/shiki-excluded.txt"
mkcrate wordy 1.0.0
run "$tmp/w.json" alpha:1.0.0:MIT:MIT foo-sys:0.1.0:MIT:MIT wordy:1.0.0:MIT:WORDS
rc=0; out="$(merge "$tmp/w.txt" --npm desktop="$tmp/m-ada3.json" prog-w="$tmp/w.json" 2>&1)" || rc=$?
[ "$rc" = 0 ] && grep -q 'the author, card #9, author@example.test.' "$tmp/w.txt" \
    && grep -q '^17. Interpretation of$' "$tmp/w.txt" \
    && pass "a licence text's own words (a ruling, Interpretation, ...) stay verbatim and pass" || fail "verbatim words" "rc=$rc $out"
rc=0; out="$(python3 "$PY" check-words "$tmp/w.txt" "$tmp/w.txt.report" 2>&1)" || rc=$?
[ "$rc" = 0 ] && [[ "$out" == *"no internal word outside the"*"verbatim upstream texts"* ]] \
    && pass "check-words passes the written list, by the report's verbatim spans" || fail "check-words pass" "rc=$rc $out"
! grep -q -i 'left out of the bundle\|grammar ada' "$tmp/w.txt" && grep -q '"grammar ada: pending a licence ruling (GPL-3.0)"' "$tmp/w.txt.report" \
    && pass "the left-out set is in the report, not the list (a notices file lists only what ships)" || fail "left out" "$(grep -n -i 'left out of\|grammar ada' "$tmp/w.txt" | head -3) $(grep -o '"grammar ada[^"]*"' "$tmp/w.txt.report")"
# The JavaScript half's upstream texts are verbatim too (one Verbatim class
# when notices.py runs as the script and npm_notices.py imports it).
: > "$fx/scripts/notices/shiki-resolved.toml"
resolved wren MIT https://example.test/wren fedcba9876543210fedcba9876543210fedcba98 LICENSE
printf 'MIT License\n\n17. Interpretation of Sections 15 and 16.\nA pending ruling.\n' > "$fx/clarify/shiki__wren@fedcba987654/LICENSE"
wsum="$(python3 -c 'import hashlib,sys;print(hashlib.sha256(open(sys.argv[1],"rb").read()).hexdigest())' "$fx/clarify/shiki__wren@fedcba987654/LICENSE")"
sed -i.bak "s/^sha256 = .*/sha256 = \"$wsum\"/" "$fx/clarify/shiki__wren@fedcba987654/SOURCE.toml"
mods "$tmp/m-wren.json" "$nm/@shikijs/langs/dist/abap.mjs" "$nm/@shikijs/langs/dist/wren.mjs"
rc=0; out="$(merge "$tmp/wren.txt" --npm desktop="$tmp/m-wren.json" prog-w="$tmp/w.json" 2>&1)" || rc=$?
[ "$rc" = 0 ] && grep -q -x '17. Interpretation of Sections 15 and 16.' "$tmp/wren.txt" \
    && python3 "$PY" check-words "$tmp/wren.txt" "$tmp/wren.txt.report" >/dev/null \
    && pass "an upstream licence text in the JavaScript half keeps its own words (Interpretation, a ruling)" || fail "npm verbatim words" "rc=$rc $out"
: > "$fx/scripts/notices/shiki-resolved.toml"
rm -f "$nm/@shikijs/langs/dist/wren.mjs"
# Our own text: a note, NOTICE.md's prose, wrapped over a line.
cp "$fx/NOTICE.md" "$tmp/NOTICE.md.keep"
python3 - "$fx/NOTICE.md" <<'PYW'
import sys
p = sys.argv[1]
s = open(p).read().replace("Fixture Sans, compiled into a renderer.",
    "Fixture Sans, compiled into a renderer. Accepted by a licence\nruling; any other font is signed\noff by a person first.")
open(p, "w").write(s)
PYW
rc=0; out="$(merge "$tmp/w2.txt" --npm desktop="$tmp/m-ada3.json" prog-w="$tmp/w.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [ ! -e "$tmp/w2.txt" ] && [[ "$out" == *"'ruling' (our own text, not an upstream licence): ruling; any other font is signed"* ]] \
    && [[ "$out" == *"'signed\noff by'"* ]] && [[ "$out" == *"internal word(s) in its own text"*"nothing written"* ]] \
    && pass "NOTICE.md's text is ours: an internal word there fails the gate, wrapped over two lines too" || fail "notice words" "rc=$rc $out"
cp "$tmp/NOTICE.md.keep" "$fx/NOTICE.md"
for w in "a ruling" "pending" "an interpretation" "signed off by someone" "card #12" "someone@example.test"; do
    python3 - "$tmp/w.txt" "$tmp/w3.txt" "$w" <<'PYW'
import sys
src, dst, w = sys.argv[1:]
s = open(src).read()
open(dst, "w").write(s.replace("  MIT  https://crates.io/crates/wordy/1.0.0", "  MIT  https://crates.io/crates/wordy/1.0.0 (%s)" % w, 1))
PYW
    rc=0; out="$(python3 "$PY" check-words "$tmp/w3.txt" "$tmp/w.txt.report" 2>&1)" || rc=$?
    [ "$rc" = 1 ] && [[ "$out" == *"line "*"wordy 1.0.0"* ]] && pass "check-words fails on our own line with: $w" || fail "check-words $w" "rc=$rc $out"
done
# An address the list must give (a Cargo author's, the one to ask for source) and a package's version stay.
for w in "    Copyright (c) the wordy authors (A Writer <a@example.test>): no licence file" "To ask, write to us at source@example.test." "wordy@1.0.0-rc.one"; do
    python3 - "$tmp/w.txt" "$tmp/w3.txt" "$w" <<'PYW'
import re, sys
src, dst, w = sys.argv[1:]
s, n = re.subn(r"^wordy 1\.0\.0  .*$", lambda _m: w, open(src).read(), count=1, flags=re.M)
assert n == 1, "no wordy row"
open(dst, "w").write(s)
PYW
    rc=0; out="$(python3 "$PY" check-words "$tmp/w3.txt" "$tmp/w.txt.report" 2>&1)" || rc=$?
    [ "$rc" = 0 ] && pass "check-words passes our own line: $w" || fail "check-words keeps $w" "rc=$rc $out"
done
rm -f "$fx/scripts/notices/shiki-excluded.txt"

echo "the server list (no renderer build) carries the Zen libraries the daemon embeds:"
rc=0; out="$(merge "$tmp/srv.txt" prog-a="$tmp/a.json" prog-b="$tmp/b.json" 2>&1)" || rc=$?
[ "$rc" = 0 ] && grep -q -x "6. The Zen widget library's JavaScript (in the daemon)" "$tmp/srv.txt" \
    && grep -q -x 'three 0.186.0  MIT  the Zen widget library (zen-lib/three@0.186.0)  \[daemon\]' "$tmp/srv.txt" \
    && grep -q 'Copyright (c) three.js authors' "$tmp/srv.txt" && ! grep -q 'k2-help\|later 2.0.0' "$tmp/srv.txt" \
    && grep -q '"three 0.186.0 (MIT)"' "$tmp/srv.txt.report" \
    && pass "the daemon's list has each embedded third-party Zen library, its licence and its text (not our own, not a download)" \
    || fail "server zen" "rc=$rc $out $(grep -n -A3 '^6\.' "$tmp/srv.txt" 2>/dev/null | head -8)"
python3 "$PY" check-words "$tmp/srv.txt" "$tmp/srv.txt.report" >/dev/null && pass "and its own text has no internal word" || fail "server words" "$(python3 "$PY" check-words "$tmp/srv.txt" "$tmp/srv.txt.report" 2>&1)"
zt="$fx/crates/k2-daemon/src/zen_lib_bundled.rs"; cp "$zt" "$tmp/zt.keep"
grep -v 'k2-help@1.0.1' "$tmp/zt.keep" > "$zt"
rc=0; out="$(merge "$tmp/srv2.txt" prog-a="$tmp/a.json" prog-b="$tmp/b.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"src/shared/zen-lib.json's bundled row k2-help@1.0.1 is not embedded in crates/k2-daemon/src/zen_lib_bundled.rs"* ]] \
    && pass "a bundled row the daemon does not embed fails the gate" || fail "zen cross-check rows" "rc=$rc $out"
sed 's|^];$|    ("extra@1.0.0", "extra.js", include_bytes!("x")),\n];|' "$tmp/zt.keep" > "$zt"
rc=0; out="$(merge "$tmp/srv3.txt" prog-a="$tmp/a.json" prog-b="$tmp/b.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"crates/k2-daemon/src/zen_lib_bundled.rs embeds extra@1.0.0, which src/shared/zen-lib.json has no bundled row for"* ]] \
    && pass "a library the daemon embeds with no bundled row fails the gate" || fail "zen cross-check table" "rc=$rc $out"
cp "$tmp/zt.keep" "$zt"
rc=0; out="$(python3 - "$ROOT" <<'PYZ' 2>&1
import sys, tomllib, pathlib
root = pathlib.Path(sys.argv[1])
sys.path.insert(0, str(root / "scripts/notices"))
import npm_notices as n
allow = set(tomllib.loads((root / "deny.toml").read_text())["licenses"]["allow"])
entries, errs = n.zen_entries(root, allow, ["daemon"])
for e in errs:
    print("ERR", e)
print("rows", len(entries), ", ".join(sorted(f"{e['key'][0]}@{e['key'][1]} {e['expr']}" for e in entries)))
sys.exit(1 if errs or not entries else 0)
PYZ
)" || rc=$?
[ "$rc" = 0 ] && pass "this tree: zen_lib_bundled.rs and zen-lib.json agree, and every third-party row passes the gate ($(head -c 60 <<<"${out#rows }")...)" || fail "this tree's Zen rows" "rc=$rc $out"
echo "  $out"

echo ""
finished=1
echo "third-party-notices: $pass passed, $fail failed"
[ "$fail" = 0 ]
