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
fail() { echo "  FAIL: $1" >&2; echo "        $2" >&2; fail=$((fail + 1)); }

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

echo "about.toml comes from deny.toml:"
rc=0; out="$(python3 "$PY" about-toml "$ROOT/deny.toml" "$tmp/about.toml" 2>&1)" || rc=$?
if [ "$rc" = 0 ]; then
    rc=0; out="$(python3 - "$ROOT/deny.toml" "$tmp/about.toml" <<'PY' 2>&1
import sys, tomllib
deny, about = (tomllib.load(open(p, "rb")) for p in sys.argv[1:])
errs = []
def want(c, w):
    if not c: errs.append(w)
want(about["accepted"] == deny["licenses"]["allow"], f"accepted = deny.toml's allow, got {about['accepted']}")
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
EOF
cat > "$fx/NOTICE.md" <<'EOF'
# NOTICE

## Third-party: some icons (MIT)

Not a font.

## Third-party: Fixture Sans 1.0 (SIL Open Font License 1.1)

Fixture Sans, compiled into a renderer.

```
## not a heading inside a fence
```

## Third-party: after the font (MIT)

Not a font either.
EOF
printf 'version = 4\n' > "$fx/Cargo.lock"
mkcrate() { # name version [NOTICE text]
    local d="$fx/reg/$1-$2"
    mkdir -p "$d"
    printf '[package]\nname = "%s"\nversion = "%s"\n' "$1" "$2" > "$d/Cargo.toml"
    printf 'license text\n' > "$d/LICENSE"
    if [ $# -ge 3 ]; then printf '%s\n' "$3" > "$d/NOTICE"; fi
}
mkcrate alpha 1.0.0
mkcrate beta 2.1.0 "Beta
Copyright 2024 The Beta Authors"
mkcrate cssparser 0.29.6
mkcrate notify 7.0.0
mkcrate gamma 0.3.0

# run <out.json> <crate spec>...: a cargo-about JSON in its real shape. A
# crate spec is name:version:expr:licence id[,id]; texts are shared by id.
run() {
    local out="$1"; shift
    python3 - "$fx" "$out" "$@" <<'PY'
import json, sys
fx, out, specs = sys.argv[1], sys.argv[2], sys.argv[3:]
TEXT = {
    "MIT": ("MIT License", "MIT License\r\n\r\nCopyright (c) 2024 The Fixture Authors <b>bold</b>\x1b[31m\r\n\r\nPermission is hereby granted...   \r\n"),
    "Apache-2.0": ("Apache License 2.0", "Apache License\nVersion 2.0, January 2004\n"),
    "MPL-2.0": ("Mozilla Public License 2.0", "Mozilla Public License Version 2.0\n"),
    "CC0-1.0": ("Creative Commons Zero v1.0 Universal", "CC0 1.0 Universal\n"),
    "GPL-3.0-only": ("GNU General Public License v3.0 only", "GNU GENERAL PUBLIC LICENSE\n"),
    "HEREDOC": ("Bad", "a\nK2_THIRD_PARTY_NOTICES_END\nb\n"),
}
def pkg(name, ver, expr):
    d = f"{fx}/reg/{name}-{ver}"
    return {"name": name, "version": ver, "id": f"registry+https://github.com/rust-lang/crates.io-index#{name}@{ver}",
            "license": expr, "source": "registry+https://github.com/rust-lang/crates.io-index",
            "manifest_path": f"{d}/Cargo.toml", "repository": None if name != "beta" else "https://example.test/beta",
            "publish": None}
licenses, crates = {}, []
for s in specs:
    name, ver, expr, ids = s.split(":")
    p = pkg(name, ver, expr)
    crates.append({"package": p, "license": expr})
    for i in [x for x in ids.split(",") if x]:
        lid = "MIT" if i == "HEREDOC" else i
        full, text = TEXT[i]
        src = f"{fx}/reg/{name}-{ver}/LICENSE"
        if name == "gamma":  # no licence file: cargo-about's standard text
            src, text = None, "MIT License\n\nThe standard text.\n"
        lic = licenses.setdefault((lid, text), {"name": full, "id": lid, "first_of_kind": False, "text": text,
                                                 "source_path": src, "used_by": []})
        lic["used_by"].append({"crate": p, "path": None})
json.dump({"overview": [], "licenses": list(licenses.values()), "crates": crates}, open(out, "w"))
PY
}

merge() { # <out> <name=json>...
    local out="$1"; shift
    python3 "$PY" merge --root "$fx" --about-version 0.9.3 --out "$out" --report "$out.report" "$@"
}

echo "merge, render and the NOTICE pick-up:"
run "$tmp/a.json" alpha:1.0.0:MIT:MIT beta:2.1.0:"MIT OR Apache-2.0":Apache-2.0 cssparser:0.29.6:MPL-2.0:MPL-2.0
run "$tmp/b.json" alpha:1.0.0:MIT:MIT notify:7.0.0:CC0-1.0:CC0-1.0 gamma:0.3.0:MIT:MIT
rc=0; out="$(merge "$tmp/list.txt" prog-a="$tmp/a.json" prog-b="$tmp/b.json" 2>&1)" || rc=$?
[ "$rc" = 0 ] && pass "two runs merge" || fail "merge" "rc=$rc $out"
list="$(cat "$tmp/list.txt" 2>/dev/null || true)"
[ "$(head -1 "$tmp/list.txt")" = "THIRD-PARTY NOTICES" ] && [ "$(tail -1 "$tmp/list.txt")" = "END OF THIRD-PARTY NOTICES" ] \
    && pass "the head and end lines" || fail "head/end" "$(head -1 "$tmp/list.txt") ... $(tail -1 "$tmp/list.txt")"
[ "$(grep -c '^alpha 1.0.0  MIT  https://crates.io/crates/alpha/1.0.0$' "$tmp/list.txt")" = 1 ] \
    && pass "a crate in both runs is listed once, with its crates.io link" || fail "alpha once" "$list"
grep -q '^beta 2.1.0  MIT OR Apache-2.0  https://example.test/beta$' "$tmp/list.txt" \
    && pass "a crate's repository is its link" || fail "beta link" "$list"
[[ "$list" == *"prog-a, prog-b"* ]] && pass "the programs are named" || fail "programs" "$list"
[[ "$list" == *"beta 2.1.0 (MIT OR Apache-2.0): NOTICE"*"Copyright 2024 The Beta Authors"* ]] \
    && pass "an Apache-2.0 crate's NOTICE file is picked up verbatim" || fail "NOTICE" "$list"
grep -q 'NOTICE picked up: beta 2.1.0 (MIT OR Apache-2.0): NOTICE' <<<"$out" \
    && pass "the pick-up is reported" || fail "NOTICE report" "$out"
[[ "$list" == *"Copyright (c) 2024 The Fixture Authors <b>bold</b>"* ]] \
    && pass "a crate's copyright line is kept, markup as plain text" || fail "copyright" "$list"
if LC_ALL=C grep -q $'\x1b\|\r' "$tmp/list.txt"; then fail "control characters" "an escape or CR survived"; else pass "no escape sequence or CR survives"; fi
grep -q '   $' "$tmp/list.txt" && fail "trailing spaces" "a line ends in spaces" || pass "no trailing spaces"
[ "$(grep -c '^Text from alpha 1.0.0: LICENSE$' "$tmp/list.txt")" = 1 ] && [ "$(grep -c '^MIT License (MIT)$' "$tmp/list.txt")" = 2 ] \
    && pass "one text per distinct MIT file (and one for the standard text)" || fail "MIT once" "$list"
[[ "$list" == *"The licence's standard text: the crates below ship no file with their own."*"Used by: gamma 0.3.0"* ]] \
    && pass "a crate with no licence file of its own is on the standard text, and says so" || fail "standard text" "$list"
grep -q '"gamma 0.3.0"' "$tmp/list.txt.report" && pass "the report lists the standard-text crates" || fail "report" "$(cat "$tmp/list.txt.report")"
[[ "$list" == *"Crates under MPL-2.0, accepted by a recorded exception (deny.toml), unmodified:"*"cssparser 0.29.6  MPL-2.0  source: https://crates.io/crates/cssparser/0.29.6"* ]] \
    && pass "the MPL-2.0 exception names its crates and where their source is" || fail "MPL" "$list"
[[ "$list" == *"Crates under CC0-1.0, accepted by a recorded exception"*"notify 7.0.0"* ]] \
    && pass "the CC0-1.0 exception names its crates" || fail "CC0" "$list"
[[ "$list" == *"Fixture Sans, compiled into a renderer."*"## not a heading inside a fence"* ]] && [[ "$list" != *"Not a font"* ]] \
    && pass "NOTICE.md's font sections, verbatim, and no other section" || fail "fonts" "$list"
[[ "$list" != *"THIRD-PARTY-NOTICES-PLACEHOLDER"* ]] && pass "no placeholder marker" || fail "marker" "$list"
merge "$tmp/list2.txt" prog-a="$tmp/a.json" prog-b="$tmp/b.json" >/dev/null 2>&1
cmp -s "$tmp/list.txt" "$tmp/list2.txt" && pass "the same input gives the same bytes" || fail "determinism" "the two lists differ"
merge "$tmp/list3.txt" prog-b="$tmp/b.json" prog-a="$tmp/a.json" >/dev/null 2>&1
[ "$(sed 1,20d "$tmp/list.txt")" = "$(sed 1,20d "$tmp/list3.txt")" ] && pass "the run order changes only the programs line" || fail "order" "$(diff "$tmp/list.txt" "$tmp/list3.txt" | head)"

echo "the gate:"
refused() { # name want run-spec...
    local name="$1" want="$2" rc=0 out; shift 2
    run "$tmp/bad.json" "$@"
    out="$(merge "$tmp/bad.txt" bad="$tmp/bad.json" 2>&1)" || rc=$?
    [ "$rc" = 1 ] && [[ "$out" == *"$want"* ]] && [ ! -e "$tmp/bad.txt" ] && pass "$name refused, nothing written" || fail "$name" "rc=$rc $out"
    rm -f "$tmp/bad.txt"
}
refused "no licence expression" "alpha 1.0.0: no licence expression" alpha:1.0.0:Unknown:
refused "no licence text" "alpha 1.0.0 (MIT): no licence text covers it" alpha:1.0.0:MIT:
refused "a licence off the allowlist" "alpha 1.0.0: GPL-3.0-only is not on deny.toml's allowlist" alpha:1.0.0:GPL-3.0-only:GPL-3.0-only
refused "MPL-2.0 on a crate with no exception" "alpha 1.0.0: MPL-2.0 is not on deny.toml's allowlist nor a recorded exception" alpha:1.0.0:MPL-2.0:MPL-2.0
refused "CC0-1.0 on another crate's exception" "beta 2.1.0: CC0-1.0 is not" beta:2.1.0:CC0-1.0:CC0-1.0
refused "a text that would end the CLI's heredoc" "has a line that is only 'K2_THIRD_PARTY_NOTICES_END'" alpha:1.0.0:MIT:HEREDOC
rc=0; out="$(merge "$tmp/bad.txt" "$tmp/a.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"a run is <name>=<cargo-about.json>"* ]] && pass "a run without its name is refused" || fail "run name" "rc=$rc $out"
echo '{"licenses": []}' > "$tmp/nocrates.json"
rc=0; out="$(merge "$tmp/bad.txt" x="$tmp/nocrates.json" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"has no crates list"* ]] && pass "JSON that is not cargo-about's is refused" || fail "shape" "rc=$rc $out"
rm -rf "$fx/reg/beta-2.1.0.moved"; mv "$fx/reg/beta-2.1.0" "$fx/reg/beta-2.1.0.moved"
rc=0; out="$(merge "$tmp/bad.txt" prog-a="$tmp/a.json" 2>&1)" || rc=$?
mv "$fx/reg/beta-2.1.0.moved" "$fx/reg/beta-2.1.0"
[ "$rc" = 1 ] && [[ "$out" == *"beta 2.1.0: its source is not at"* ]] && pass "a crate whose source isn't fetched is refused" || fail "no source" "rc=$rc $out"

echo "the placeholder:"
rc=0; out="$(bash "$SH" placeholder-check 2>&1)" || rc=$?
[ "$rc" = 0 ] && pass "the committed cli/text/third-party-notices.txt is the placeholder" || fail "committed placeholder" "rc=$rc $out"
python3 "$PY" placeholder > "$tmp/ph.txt"
cmp -s "$tmp/ph.txt" "$ROOT/cli/text/third-party-notices.txt" && pass "notices.py placeholder prints it byte for byte" || fail "placeholder bytes" "differ"
cp "$tmp/list.txt" "$tmp/real.txt"
rc=0; out="$(python3 "$PY" check-placeholder "$tmp/real.txt" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"is not the placeholder"* ]] && pass "a real list where git holds the placeholder is refused" || fail "real committed" "rc=$rc $out"
grep -q '^THIRD-PARTY-NOTICES-PLACEHOLDER:not-generated$' "$ROOT/cli/text/third-party-notices.txt" \
    && pass "the placeholder carries its marker line" || fail "marker line" "missing"

echo "the release check:"
printf 'ELF....' > "$tmp/bin-ok"; cat "$tmp/list.txt" >> "$tmp/bin-ok"; printf '....' >> "$tmp/bin-ok"
cp "$tmp/list.txt" "$tmp/asset.txt"
rc=0; out="$(bash "$SH" release-check "$tmp/list.txt" --asset "$tmp/asset.txt" --embedded "$tmp/bin-ok" 2>&1)" || rc=$?
[ "$rc" = 0 ] && [[ "$out" == *"2 file(s) hold it"* ]] && pass "a generated list, its asset and a binary that holds it pass" || fail "release ok" "rc=$rc $out"
rel_refused() { # name want args...
    local name="$1" want="$2" rc=0 out; shift 2
    out="$(bash "$SH" release-check "$@" 2>&1)" || rc=$?
    [ "$rc" = 1 ] && [[ "$out" == *"$want"* ]] && pass "$name refused" || fail "$name" "rc=$rc $out"
}
rel_refused "the placeholder as the release's list" "is the placeholder: generate the list" "$ROOT/cli/text/third-party-notices.txt"
printf 'x\n' >> "$tmp/asset.txt"
rel_refused "an asset that differs by a byte" "is not byte-identical" "$tmp/list.txt" --asset "$tmp/asset.txt"
{ cat "$tmp/list.txt"; cat "$tmp/ph.txt"; } > "$tmp/bin-ph"
rel_refused "a binary that also holds the placeholder" "holds the placeholder marker" "$tmp/list.txt" --embedded "$tmp/bin-ph"
cat "$tmp/ph.txt" > "$tmp/bin-old"
rel_refused "a binary built before the list" "does not hold the generated list's bytes" "$tmp/list.txt" --embedded "$tmp/bin-old"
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
pins="$(grep -cE '^ *(Linux-x86_64|Linux-aarch64|Darwin-arm64)\) +echo "[a-z0-9_-]+ [0-9a-f]{64}"' "$SH")"
[ "$pins" = 3 ] && pass "three pinned builds, each with its sha256" || fail "pins" "found $pins"
grep -q '^CARGO_ABOUT_VERSION="[0-9]*\.[0-9]*\.[0-9]*"$' "$SH" && pass "cargo-about pinned to an exact version" || fail "version pin" "no exact version"

# A tree the script runs on: itself, notices.py, cargo-deny.sh (for
# SHIPPED), and the fixture's deny.toml, NOTICE.md, Cargo.lock and crates.
gt="$tmp/gen"
mkdir -p "$gt/scripts/notices" "$gt/scripts/ci" "$gt/cli/text" "$gt/crates/one" "$gt/crates/two"
cp "$SH" "$PY" "$gt/scripts/notices/"
cp "$fx/deny.toml" "$fx/NOTICE.md" "$fx/Cargo.lock" "$gt/"
printf '[package]\nname = "one"\n' > "$gt/crates/one/Cargo.toml"
printf '[package]\nname = "two"\n' > "$gt/crates/two/Cargo.toml"
printf '#!/usr/bin/env bash\ncase "$1" in shipped) printf "%%s\\n" crates/one:one crates/two:two ;; *) exit 2 ;; esac\n' > "$gt/scripts/ci/cargo-deny.sh"
python3 "$PY" placeholder > "$gt/cli/text/third-party-notices.txt"
run "$tmp/one.json" alpha:1.0.0:MIT:MIT beta:2.1.0:"MIT OR Apache-2.0":Apache-2.0
run "$tmp/two.json" alpha:1.0.0:MIT:MIT
cat > "$tmp/stub/cargo" <<EOF
#!/usr/bin/env bash
[ "\$*" = "fetch --locked" ] || { echo "stub cargo: unexpected \$*" >&2; exit 9; }
echo fetched >> "$tmp/cargo.log"
EOF
cat > "$tmp/stub/cargo-about" <<EOF
#!/usr/bin/env bash
[ "\$1" = --version ] && { echo "cargo-about 0.9.3"; exit 0; }
echo "\$*" >> "$tmp/about.log"
while [ \$# -gt 0 ]; do case "\$1" in --manifest-path) m="\$2"; shift ;; -o) o="\$2"; shift ;; -c) c="\$2"; shift ;; esac; shift; done
grep -q '^accepted = \["MIT", "Apache-2.0"\]$' "\$c" || { echo "stub cargo-about: about.toml not from deny.toml" >&2; exit 9; }
case "\$m" in */one/Cargo.toml) cp "$tmp/one.json" "\$o" ;; */two/Cargo.toml) cp "$tmp/two.json" "\$o" ;; *) exit 9 ;; esac
EOF
chmod +x "$tmp/stub/cargo" "$tmp/stub/cargo-about"
rc=0; out="$(PATH="$tmp/stub:$PATH" bash "$gt/scripts/notices/third-party-notices.sh" generate --report "$tmp/gen.report" 2>&1)" || rc=$?
[ "$rc" = 0 ] && [[ "$out" == *"2 shipped crates -> $gt/cli/text/third-party-notices.txt"* ]] \
    && pass "generate runs cargo-about once per SHIPPED crate and writes the placeholder's place" || fail "generate" "rc=$rc $out"
[ "$(grep -c -- '--frozen --fail --format json' "$tmp/about.log" 2>/dev/null)" = 2 ] && grep -q -- '--manifest-path .*/crates/two/Cargo.toml' "$tmp/about.log" \
    && pass "each run is --frozen, --fail, JSON, its own manifest" || fail "run flags" "$(cat "$tmp/about.log" 2>/dev/null)"
grep -q -- '--all-features\|--workspace' "$tmp/about.log" && fail "features" "a run widened the graph" || pass "never --all-features or --workspace"
[ "$(cat "$tmp/cargo.log" 2>/dev/null)" = fetched ] && pass "cargo fetch --locked first, once" || fail "fetch" "$(cat "$tmp/cargo.log" 2>/dev/null)"
head -1 "$gt/cli/text/third-party-notices.txt" | grep -qx 'THIRD-PARTY NOTICES' && pass "the written file is a generated list" || fail "written" "$(head -3 "$gt/cli/text/third-party-notices.txt")"
printf '#!/usr/bin/env bash\necho "cargo-about 0.9.2"\n' > "$tmp/stub/old-about"; chmod +x "$tmp/stub/old-about"
rc=0; out="$(PATH="$tmp/stub:$PATH" bash "$gt/scripts/notices/third-party-notices.sh" generate "$tmp/stub/old-about" --out "$tmp/x.txt" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"is not cargo-about 0.9.3"* ]] && pass "another cargo-about version is refused" || fail "version" "rc=$rc $out"

echo ""
echo "third-party-notices: $pass passed, $fail failed"
[ "$fail" = 0 ]
