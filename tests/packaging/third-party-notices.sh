#!/usr/bin/env bash
# scripts/check-third-party-notices.sh on a copy of the tree: it passes on
# the real files, and fails on each way the one notices file
# (THIRD-PARTY-NOTICES.txt: the generated list, with NOTICE.md and
# scripts/notices/supplement.md in it as they are) can lose a notice, and
# each way an output can lose it or ship a second one (third-party licence
# notices must ship in every package). A list is made here from the tree's
# own inputs, in the generated list's shape (the generator's own test is
# third-party-notices-generator.sh). No build; temp dirs only. The .deb
# cases need dpkg-deb (Linux).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
CHECK="$ROOT/scripts/check-third-party-notices.sh"
WORK="$(mktemp -d)"
# The exit status survives the clean-up. bash 3.2 hands this trap a 0
# after a set -u crash, so a run that stopped before its summary exits 1.
finished=0
trap 'rc=$?; rm -rf "$WORK"; [ "$rc" != 0 ] || [ "$finished" = 1 ] || rc=1; exit $rc' EXIT

pass=0
fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
no() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }

fresh() {
    rm -rf "$WORK/t" "$WORK/app" "$WORK/web" "$WORK/list.txt"
    mkdir -p "$WORK/t/src-tauri" "$WORK/t/scripts/notices" "$WORK/t/scripts/brand" "$WORK/t/scripts/ci" "$WORK/t/scripts/lib" "$WORK/t/packaging/arch"
    cp "$ROOT/NOTICE.md" "$ROOT/vite.config.web.ts" "$ROOT/package.json" "$ROOT/deny.toml" "$ROOT/Cargo.lock" "$ROOT/bun.lock" "$WORK/t/"
    cp -R "$ROOT/resources" "$WORK/t/resources"
    cp "$ROOT/src-tauri/tauri.conf.json" "$WORK/t/src-tauri/"
    cp "$ROOT/scripts/package-daemon-deb.sh" "$ROOT/scripts/release.sh" "$WORK/t/scripts/"
    cp "$ROOT/scripts/ci/build-linux-app.sh" "$WORK/t/scripts/ci/"
    cp "$ROOT/scripts/lib/build-binaries.sh" "$WORK/t/scripts/lib/"
    mkdir -p "$WORK/t/.github/workflows"
    cp "$ROOT/.github/workflows/app-linux.yml" "$ROOT/.github/workflows/arch-package.yml" "$ROOT/.github/workflows/daemon-binaries.yml" "$WORK/t/.github/workflows/"
    cp "$ROOT/scripts/notices/web-notices-plugin.mjs" "$ROOT/scripts/notices/supplement.md" "$ROOT/scripts/notices/sections.toml" "$WORK/t/scripts/notices/"
    # The brand build's MPL list (the fixture below covers its rows).
    cp "$ROOT/scripts/brand/mpl-files.tsv" "$WORK/t/scripts/brand/"
    cp "$ROOT/packaging/arch/PKGBUILD" "$WORK/t/packaging/arch/"
    # Every file the supplement copies or names (its BEGIN blocks and IN THE
    # GENERATED LIST lines; an npm one as node_modules would hold it), and
    # the .pptx fonts' folders (their licence and authors' files only).
    python3 -I - "$ROOT" "$WORK/t" <<'PY'
import os, re, shutil, sys
root, dst = sys.argv[1], sys.argv[2]
s = open(os.path.join(root, "scripts/notices/supplement.md"), encoding="utf-8").read()
for names in re.findall(r"<!-- (?:BEGIN (?:FILE(?: lines=\d+-\d+)?|COMMENTS)|IN THE GENERATED LIST): ([^>]+?) -->", s):
    for n in names.split():
        if n.startswith("npm:"):
            pkg, _sep, f = n[4:].rpartition("/")
            p = os.path.join(dst, "node_modules", pkg.rsplit("@", 1)[0], f)
            os.makedirs(os.path.dirname(p), exist_ok=True)
            open(p, "w").write(f"The licence file of {pkg}.\n")
            name, ver = pkg.rsplit("@", 1)
            open(os.path.join(os.path.dirname(p), "package.json"), "w").write('{"name": "%s", "version": "%s"}\n' % (name, ver))
            continue
        os.makedirs(os.path.dirname(os.path.join(dst, n)), exist_ok=True)
        shutil.copyfile(os.path.join(root, n), os.path.join(dst, n))
# The crates the section map ships with (their manifests: the map's gate
# checks each folder holds one).
import tomllib
for r in tomllib.load(open(os.path.join(root, "scripts/notices/sections.toml"), "rb"))["section"]:
    for w in r["ships"]:
        if w not in ("all", "app", "public"):
            os.makedirs(os.path.join(dst, w), exist_ok=True)
            shutil.copyfile(os.path.join(root, w, "Cargo.toml"), os.path.join(dst, w, "Cargo.toml"))
fonts = "crates/k2-deckrender/fonts"
for d in os.listdir(os.path.join(root, fonts)):
    if os.path.isdir(os.path.join(root, fonts, d)):
        for n in os.listdir(os.path.join(root, fonts, d)):
            if not n.lower().endswith((".ttf", ".otf")):
                os.makedirs(os.path.join(dst, fonts, d), exist_ok=True)
                shutil.copyfile(os.path.join(root, fonts, d, n), os.path.join(dst, fonts, d, n))
PY
}

run() { K2_NOTICES_ROOT="$WORK/t" bash "$CHECK" "$@" >"$WORK/out" 2>&1; }

expect_pass() {
    if run "${@:2}"; then ok "$1"; else no "$1"; cat "$WORK/out" >&2; fi
}

expect_fail() {
    local label="$1" want="$2"
    shift 2
    if run "$@"; then
        no "$label (the check passed)"
    elif grep -qF -- "$want" "$WORK/out"; then
        ok "$label"
    else
        no "$label (no '$want' in the output)"
        cat "$WORK/out" >&2
    fi
}

# Python edits: no sed -i portability trouble, and fail loud when the text
# to change is not there.
edit() { replace_in "$WORK/t/$1" "$2" "$3"; }
replace_in() {
    python3 -I - "$1" "$2" "$3" <<'PY'
import sys
path, old, new = sys.argv[1], sys.argv[2], sys.argv[3]
s = open(path, encoding="utf-8").read()
if old not in s:
    sys.exit(f"replace_in: {old!r} not in {path}")
open(path, "w", encoding="utf-8").write(s.replace(old, new, 1))
PY
}

# mklist <file>: a list in the generated list's shape, from the tree copy's
# inputs: the generated part's required texts, each MPL-2.0 crate's source
# lines, the MPL-2.0 text once, the texts the supplement names, DOMPurify's
# row, then NOTICE.md and the supplement as they are.
mklist() {
    python3 -I - "$ROOT" "$WORK/t" "$1" <<'PY'
import importlib.util, os, re, sys
root, t, out = sys.argv[1:]
spec = importlib.util.spec_from_file_location("notices", os.path.join(root, "scripts/notices/notices.py"))
N = importlib.util.module_from_spec(spec); spec.loader.exec_module(N)
rd = lambda p: open(os.path.join(t, p), encoding="utf-8").read()
o = [N.HEAD, ""]
o += ["PostgreSQL Database Management System", "Portions Copyright (c) 1994, The Regents of the University of California",
      "Copyright (c) 2015, Lukas Fittl", "Copyright (c) 2008-2018, Dave Benson and the protobuf-c authors.",
      "Copyright (C) 2012-2020 Yann Collet", "Copyright (c) 1983, 1995, 1996 Eric P. Allman",
      "Copyright (c) 1998 Todd C. Miller", "The author disclaims copyright to this source code.",
      "May you share freely, never taking more than you give.", "Copyright (c) 2014 The rusqlite developers",
      "Copyright (C) 1984, 1989, 1990, 2000, 2001, 2002, 2003, 2004, 2005, 2006", ""]
locked = {}
for pkg in rd("Cargo.lock").split("[[package]]")[1:]:
    n = re.search(r'^name = "([^"]+)"', pkg, re.M); v = re.search(r'^version = "([^"]+)"', pkg, re.M)
    if n and v:
        locked.setdefault(n.group(1), []).append(v.group(1))
for c in ("cssparser", "cssparser-macros", "selectors", "dtoa-short", "option-ext"):
    for v in locked.get(c, []):
        o += [f"  {c} {v}  MPL-2.0", f"    Source Code Form: https://crates.io/crates/{c}/{v}", f"    {c} {v} is used unmodified."]
o += ["", "-" * 72, "Mozilla Public License 2.0 (MPL-2.0)", "", "Mozilla Public License Version 2.0",
      "==================================", "", "1. Definitions", "--------------", "", "The text.", ""]
sup = rd("scripts/notices/supplement.md")
for names in re.findall(r"^<!-- IN THE GENERATED LIST: ([^>]+?) -->$", sup, re.M):
    n = names.split()[0]
    p = os.path.join(t, "node_modules", n[4:].rpartition("/")[0].rsplit("@", 1)[0], n.rpartition("/")[2]) if n.startswith("npm:") else os.path.join(t, n)
    o += ["-" * 72, f"From {n}", "", N.clean(N.decode(open(p, "rb").read())).rstrip("\n"), ""]
o += [N.RULE, "6. The app's JavaScript (its web interface)", N.RULE, "",
      "dompurify 3.4.17  Apache-2.0 OR MPL-2.0 (used under Apache-2.0)  the Zen widget library  [desktop]", ""]
for rel, title in N.APPENDICES:
    o += [N.RULE, title, N.RULE, "", rd(rel).rstrip("\n"), ""]
o += [N.END]
open(out, "w", encoding="utf-8").write("\n".join(o) + "\n")
PY
}

VER="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["version"])' "$ROOT/package.json")"

echo "── third-party notices check: the hand-kept inputs and the packaging ──"
fresh
expect_pass "the real tree passes"

fresh
printf '\n## Third-party: a new library (MIT)\n\nNew.\n' >> "$WORK/t/NOTICE.md"
expect_fail "a new NOTICE.md section the section map doesn't place" "the section '## Third-party: a new library (MIT)' has no row in scripts/notices/sections.toml"

fresh
printf '\n## Third-party: tao-macros (MIT)\n\nMacros.\n' >> "$WORK/t/NOTICE.md"
expect_fail "a new section that shares a mapped section's first word takes no row by accident" "the section '## Third-party: tao-macros (MIT)' has no row in scripts/notices/sections.toml"
fresh
edit scripts/notices/sections.toml 'ships = ["third_party/tao"]' 'ships = ["third_party/taoo"]'
expect_fail "a section shipping with a folder that holds no crate" "ships with 'third_party/taoo', which is no folder holding a Cargo.toml"

fresh
printf 'a hand-kept file\n' > "$WORK/t/resources/THIRD-PARTY-NOTICES.md"
expect_fail "the hand-kept .md back in the tree" "resources/THIRD-PARTY-NOTICES.md is back"

fresh
rm "$WORK/t/scripts/notices/supplement.md"
expect_fail "the supplement is gone" "scripts/notices/supplement.md is missing"

fresh
edit scripts/notices/supplement.md "Written offer:" "Offer:"
expect_fail "the supplement's libgit2 source offer is gone (no list needed)" "scripts/notices/supplement.md lacks: Written offer:"
fresh
edit scripts/notices/supplement.md "OpenSSL 3 ships no NOTICE file" "OpenSSL 3"
expect_fail "the supplement's OpenSSL note is gone" "scripts/notices/supplement.md lacks: OpenSSL 3 ships no NOTICE file"
fresh
edit scripts/notices/supplement.md "##### Known incomplete" "##### Incomplete"
expect_fail "the supplement's Mermaid note is gone" "scripts/notices/supplement.md lacks: ##### Known incomplete"

fresh
printf '\n<!-- BEGIN NOTICE.md -->\n' >> "$WORK/t/scripts/notices/supplement.md"
expect_fail "the supplement copies NOTICE.md" "holds a copy of NOTICE.md: the list appends NOTICE.md itself"

fresh
printf '\nMozilla Public License Version 2.0\n' >> "$WORK/t/scripts/notices/supplement.md"
expect_fail "the supplement carries the MPL-2.0 text" "holds the MPL-2.0 text: the list holds it once, in section 2"

fresh
printf 'one more line\n' >> "$WORK/t/crates/k2-deckrender/fonts/gelasio-1.008/AUTHORS.txt"
expect_fail "a font's authors' file changed, the supplement's copy not" "copy of crates/k2-deckrender/fonts/gelasio-1.008/AUTHORS.txt differs"

fresh
printf 'changed\n' >> "$WORK/t/crates/k2-vault/data/public_suffix_list.dat"
expect_pass "a line range copy ignores lines after it"

fresh
edit src/renderer/public/vendor/mermaid.min.js "js-yaml 4.1.1" "js-yaml 4.1.2"
expect_fail "the bundle's licence comments changed, the supplement's copy not" "bundled licence comments differs"

fresh
rm "$WORK/t/third_party/wry/LICENSE-MIT"
expect_fail "a file the list is said to carry is gone" "says the list carries third_party/wry/LICENSE-MIT, which is gone"

fresh
mkdir -p "$WORK/t/third_party/newdep"
printf 'MIT\n' > "$WORK/t/third_party/newdep/LICENSE"
printf '\n| **License** | **MIT** — full text in `third_party/newdep/LICENSE` |\n' >> "$WORK/t/NOTICE.md"
expect_fail "a new pointer to a non-shipping file" "NOTICE.md points to third_party/newdep/LICENSE, which does not ship"

# The .pptx fonts.
drop_block() { # <file in the supplement's FILE block>: the block goes
    python3 -I - "$WORK/t/scripts/notices/supplement.md" "$1" <<'PY'
import re, sys
path, name = sys.argv[1], sys.argv[2]
s = open(path, encoding="utf-8").read()
pat = re.compile(r"<!-- BEGIN FILE: " + re.escape(name) + r" -->\n~~~~text\n.*?~~~~\n<!-- END FILE -->\n", re.S)
if not pat.search(s):
    sys.exit(f"drop_block: no FILE block for {name}")
open(path, "w", encoding="utf-8").write(pat.sub("", s, count=1))
PY
}
fresh
drop_block crates/k2-deckrender/fonts/poppins-4.004/OFL.txt
expect_fail "a font family's OFL left out" "crates/k2-deckrender/fonts/poppins-4.004/OFL.txt is not in the supplement"
fresh
drop_block crates/k2-deckrender/fonts/carlito-1.104/AUTHORS.txt
expect_fail "a font family's authors' file left out" "crates/k2-deckrender/fonts/carlito-1.104/AUTHORS.txt is not in the supplement"
fresh
drop_block crates/k2-deckrender/fonts/roboto-3.015/FONTLOG.txt
expect_fail "Roboto's FONTLOG left out" "crates/k2-deckrender/fonts/roboto-3.015/FONTLOG.txt is not in the supplement"
fresh
printf 'Font log.\n' > "$WORK/t/crates/k2-deckrender/fonts/gelasio-1.008/FONTLOG.txt"
expect_fail "a new FONTLOG beside a font, not in the supplement" "crates/k2-deckrender/fonts/gelasio-1.008/FONTLOG.txt is not in the supplement"
fresh
edit scripts/notices/supplement.md "#### Poppins 4.004

No FONTLOG is provided by the font's authors." "#### Poppins 4.004
"
expect_fail "a family with no FONTLOG that doesn't say so" "crates/k2-deckrender/fonts/poppins-4.004 has no FONTLOG, and no section that names it says"

# --npm: the supplement's npm items against bun.lock and node_modules.
fresh
expect_pass "--npm: the supplement's npm item is bun.lock's and node_modules' at its version" --npm
python3 -c 'import json,sys; p=sys.argv[1]; d=json.load(open(p)); d["version"]="9.9.9"; json.dump(d, open(p,"w"))' "$WORK/t/node_modules/@codemirror/merge/package.json"
expect_fail "--npm: node_modules holds another version than the supplement names" "node_modules holds @codemirror/merge 9.9.9" --npm
fresh
python3 - "$WORK/t/scripts/notices/supplement.md" <<'PYN'
import re, sys
p = sys.argv[1]; s = open(p).read()
s2 = re.sub(r"^<!-- IN THE GENERATED LIST: npm:[^>]+ -->\n", "", s, flags=re.M)
assert s2 != s
open(p, "w").write(s2)
PYN
expect_fail "--npm with no npm item at all" "has no npm item: the --npm step would check nothing" --npm

# The release tag, in the hand-kept inputs.
fresh
edit scripts/notices/supplement.md "/K2/blob/v$VER/crates" "/K2/blob/v<version>/crates"
expect_fail "the placeholder in the supplement" "supplement.md holds the placeholder v<version>"
fresh
edit NOTICE.md "/K2/tree/v$VER/resources/notices/shiki-hcl-SOURCE" "/K2/tree/v<version>/resources/notices/shiki-hcl-SOURCE"
expect_fail "the placeholder in NOTICE.md" "NOTICE.md holds the placeholder v<version>"
fresh
printf '\nSee v<version>.\n' >> "$WORK/t/scripts/notices/supplement.md"
expect_fail "the placeholder outside a link" "holds the placeholder v<version>"
fresh
edit scripts/notices/supplement.md "/K2/blob/v$VER/crates" "/K2/blob/v0.0.1/crates"
expect_fail "the supplement names another version" "links K2's source at v0.0.1, but this is $VER"
fresh
edit package.json "\"version\": \"$VER\"" '"version": "9.8.7"'
expect_fail "a release commit whose notices name another version than package.json's" "links K2's source at v$VER, but this is 9.8.7"
expect_pass "--set-tag 9.8.7 writes the release's tag" --set-tag 9.8.7
expect_pass "the tree then passes at package.json's 9.8.7"
n_notice="$(grep -o 'Alakazam-211/K2/[a-z]*/v9\.8\.7/' "$WORK/t/NOTICE.md" | wc -l | tr -d ' ')"
n_sup="$(grep -o 'Alakazam-211/K2/[a-z]*/v9\.8\.7/' "$WORK/t/scripts/notices/supplement.md" | wc -l | tr -d ' ')"
[ "$n_notice" = 6 ] && [ "$n_sup" = 1 ] && ! grep -qF "/v$VER/" "$WORK/t/NOTICE.md" "$WORK/t/scripts/notices/supplement.md" \
    && ok "--set-tag moves all seven links (six shiki files in NOTICE.md, the Public Suffix List in the supplement)" \
    || no "--set-tag moves all seven links: NOTICE.md $n_notice, the supplement $n_sup"
fresh
edit scripts/notices/supplement.md "/K2/blob/v$VER/crates" "/K2/blob/v<version>/crates"
expect_pass "--set-tag replaces the placeholder too" --set-tag "$VER"
expect_fail "--set-tag refuses what is not a release version" "not a release version" --set-tag next

# The repo moves (Alakazam-211/K2 -> AlakazamLabs/K5, scripts/lib/
# release-repo.sh): links to K2's source pass under either name, and
# --set-tag keeps the name a link has; any other owner fails.
fresh
for f in NOTICE.md scripts/notices/supplement.md; do
    python3 -I -c 'import sys; p = sys.argv[1]; s = open(p, encoding="utf-8").read(); o = "https://github.com/Alakazam-211/K2/"
if o not in s: sys.exit(f"{o!r} not in {p}")
open(p, "w", encoding="utf-8").write(s.replace(o, "https://github.com/AlakazamLabs/K5/"))' "$WORK/t/$f"
done
expect_pass "links to K2's source under the repo's new name"
expect_pass "--set-tag under the new name" --set-tag 9.8.7
n_links="$(cat "$WORK/t/NOTICE.md" "$WORK/t/scripts/notices/supplement.md" | grep -o 'AlakazamLabs/K5/[a-z]*/v9\.8\.7/' | wc -l | tr -d ' ')"
[ "$n_links" = 7 ] && ! grep -qF "Alakazam-211/K2/" "$WORK/t/NOTICE.md" "$WORK/t/scripts/notices/supplement.md" \
    && ok "--set-tag moves the seven links and keeps the new name" || no "--set-tag under the new name: $n_links links"
fresh
edit scripts/notices/supplement.md "https://github.com/Alakazam-211/K2/blob/v$VER/crates/k2-vault/data/public_suffix_list.dat" "https://github.com/Example-Org/K2/blob/v$VER/crates/k2-vault/data/public_suffix_list.dat"
expect_fail "a link to K2's source under a name that isn't the repo's" "lacks: https://github.com/Alakazam-211/K2/blob/v$VER/crates/k2-vault/data/public_suffix_list.dat (or the same under another of the repo's names"

# scripts/brand/mpl-files.tsv's rows the hand-kept inputs carry.
fresh
rm "$WORK/t/scripts/brand/mpl-files.tsv"
expect_fail "a tree without scripts/brand/mpl-files.tsv (rule 5 would check nothing)" "scripts/brand/mpl-files.tsv is missing"
mpl_fixture() {
    printf '# fixture\n' > "$WORK/t/scripts/brand/mpl-files.tsv"
    printf '%s\tMPL-2.0\tx\n' \
        'cargo:cssparser@0.38.0' \
        'npm:@shikijs/langs@4.0.2/dist/hcl.mjs' \
        'crates/k2-vault/data/public_suffix_list.dat' \
        'resources/notices/shiki-hcl-CONVERTED-tm-grammars-*.json' \
        >> "$WORK/t/scripts/brand/mpl-files.tsv"
    printf 'npm:dompurify@3.4.17/dist/**\tMPL-2.0 OR Apache-2.0\tx\n' >> "$WORK/t/scripts/brand/mpl-files.tsv"
}
fresh
mpl_fixture
expect_pass "mpl-files.tsv's rows each have their source line (DOMPurify's MPL-2.0 OR Apache-2.0 row needs none)"
fresh
mpl_fixture
edit NOTICE.md "(https://www.npmjs.com/package/@shikijs/langs/v/4.0.2)" "(npm)"
expect_fail "the npm row's line removed" "npm:@shikijs/langs@4.0.2/dist/hcl.mjs (scripts/brand/mpl-files.tsv line 3): no source line https://www.npmjs.com/package/@shikijs/langs/v/4.0.2"
fresh
mpl_fixture
edit NOTICE.md "\`https://github.com/Alakazam-211/K2/tree/v$VER/resources/notices/shiki-hcl-CONVERTED-tm-grammars-1.31.6.json\`" 'the converted file'
expect_fail "a shipped MPL file without its K2 link" "no source line https://github.com/Alakazam-211/K2/tree/v$VER/resources/notices/shiki-hcl-CONVERTED-tm-grammars-1.31.6.json"
fresh
mpl_fixture
printf 'resources/notices/gone.json\tMPL-2.0\tx\n' >> "$WORK/t/scripts/brand/mpl-files.tsv"
expect_fail "an MPL row naming nothing" "resources/notices/gone.json (scripts/brand/mpl-files.tsv line 7): names no file in the tree"

# The packaging: each output ships resources/third-party-notices.txt, and
# nothing ships the hand-kept .md.
fresh
edit src-tauri/tauri.conf.json '"../resources/third-party-notices.txt", ' ''
expect_fail "the app bundle drops the list" "lacks ../resources/third-party-notices.txt"
fresh
edit src-tauri/tauri.conf.json '"../resources/third-party-notices.txt", ' '"../resources/third-party-notices.txt", "../resources/THIRD-PARTY-NOTICES.md", '
expect_fail "the app bundle ships the .md beside it" "still bundles ../resources/THIRD-PARTY-NOTICES.md"
fresh
edit src-tauri/tauri.conf.json '"../resources/notices/shiki-hcl-SOURCE.tmGrammar.json", ' ''
expect_fail "the app bundle drops an MPL Source Code Form" "lacks ../resources/notices/shiki-hcl-SOURCE.tmGrammar.json"
fresh
edit scripts/package-daemon-deb.sh '"$PKGROOT/usr/share/doc/k2-daemon/THIRD-PARTY-NOTICES.txt"' '"$PKGROOT/usr/share/doc/k2-daemon/X"'
expect_fail "the server .deb drops the list" "server .deb"
fresh
edit packaging/arch/PKGBUILD '"${pkgdir}/usr/share/licenses/${pkgname}/THIRD-PARTY-NOTICES.txt"' '"${pkgdir}/usr/share/licenses/${pkgname}/X"'
expect_fail "the Arch package drops the list" "Arch package"
fresh
edit packaging/arch/PKGBUILD '"${tree}"/resources/notices/*' '"${tree}"/resources/none/*'
expect_fail "the Arch package drops resources/notices" "Arch package"
fresh
edit vite.config.web.ts ', webNoticesPlugin(__dirname)' ''
expect_fail "the web build drops the plugin" "web app"
fresh
edit scripts/notices/web-notices-plugin.mjs "name: 'THIRD-PARTY-NOTICES.txt'" "name: 'NOTICES.txt'"
expect_fail "the web build ships the list under another name" "web app"
fresh
printf '# resources/THIRD-PARTY-NOTICES.md\n' >> "$WORK/t/scripts/ci/build-linux-app.sh"
expect_fail "a build script names the .md again" "scripts/ci/build-linux-app.sh still names resources/THIRD-PARTY-NOTICES.md"
fresh
edit scripts/release.sh 'bash scripts/check-third-party-notices.sh --set-tag "${VERSION}"' 'true'
expect_fail "release.sh Step 1 drops --set-tag" "release: scripts/release.sh does not run --set-tag"
fresh
edit scripts/release.sh '    NOTICE.md scripts/notices/supplement.md
' ''
expect_fail "the release commit leaves the notices out" "RELEASE_COMMIT_FILES lacks NOTICE.md or scripts/notices/supplement.md"
fresh
edit scripts/release.sh '    NOTICE.md scripts/notices/supplement.md
' '    NOTICE.md scripts/notices/supplement.md resources/THIRD-PARTY-NOTICES.md
'
expect_fail "the release commit still names the .md" "RELEASE_COMMIT_FILES still names resources/THIRD-PARTY-NOTICES.md"

# The packages that ship the app make the list with its JavaScript and check it.
fresh
edit .github/workflows/app-linux.yml 'bash scripts/notices/third-party-notices.sh build "$RUNNER_TEMP/notices-tools"' 'bash scripts/notices/third-party-notices.sh generate "$RUNNER_TEMP/notices-tools/cargo-about"'
expect_fail "the GitHub Linux-app packages made from a list with no JavaScript" ".github/workflows/app-linux.yml does not make the list with its JavaScript"
fresh
edit .github/workflows/arch-package.yml 'bash scripts/check-third-party-notices.sh --list resources/third-party-notices.txt --for-app' 'true'
expect_fail "the Arch package's list not checked as an app's" ".github/workflows/arch-package.yml does not make the list with its JavaScript"
fresh
edit .github/workflows/daemon-binaries.yml 'bash scripts/notices/third-party-notices.sh build "$RUNNER_TEMP/notices-tools"' 'bash scripts/notices/third-party-notices.sh generate "$RUNNER_TEMP/notices-tools/cargo-about"'
expect_fail "the daemons' release build made from a list with no JavaScript" ".github/workflows/daemon-binaries.yml does not make the list with its JavaScript"

echo "── a list (--list): the one notices file ──"
fresh
mklist "$WORK/list.txt"
expect_pass "a list in the generated list's shape passes" --list "$WORK/list.txt"
L="$WORK/list.txt"
lfail() { # label want old new: the list with one edit fails
    fresh; mklist "$L"; replace_in "$L" "$3" "$4"
    expect_fail "$1" "$2" --list "$L"
}
fresh
python3 "$ROOT/scripts/notices/notices.py" placeholder > "$L"
expect_fail "the placeholder as the list" "is the placeholder (not generated)" --list "$L"
lfail "the Bison skeleton's FSF copyright line gone" "lacks: Copyright (C) 1984, 1989, 1990, 2000, 2001, 2002, 2003, 2004, 2005, 2006" "Copyright (C) 1984, 1989, 1990, 2000, 2001, 2002, 2003, 2004, 2005, 2006" "Copyright (C) the FSF"
lfail "the snprintf notice gone (a required line)" "lacks: Copyright (c) 1983, 1995, 1996 Eric P. Allman" "Copyright (c) 1983, 1995, 1996 Eric P. Allman" "Copyright"
lfail "a NOTICE.md line gone" "lacks NOTICE.md's line" "## Trademarks" "## Marks"
lfail "a supplement block gone" "lacks the supplement's block FILE crates/k2-deckrender/fonts/roboto-3.015/FONTLOG.txt" "<!-- BEGIN FILE: crates/k2-deckrender/fonts/roboto-3.015/FONTLOG.txt -->" "<!-- FILE: roboto's FONTLOG -->"
lfail "a text the supplement names, not in the list" "lacks third_party/wry/LICENSE-MIT's text" "From third_party/wry/LICENSE-MIT

MIT License" "From third_party/wry/LICENSE-MIT

A licence"
lfail "the MPL-2.0 text alone twice" "prints the MPL-2.0 text alone 2 times" "The text.
" "The text.

------------------------------------------------------------------------
Mozilla Public License Version 2.0

1. Definitions

Another copy.
"
lfail "the MPL-2.0 text missing" "prints the MPL-2.0 text alone 0 times" "Mozilla Public License Version 2.0
==================================" "MPL
=="
lfail "a combined licence file twice" "a combined licence file (MPL-2.0 with another licence) more than once" "The text.
" "The text.

------------------------------------------------------------------------
Apache License
Mozilla Public License Version 2.0
1. Definitions
Either one.
------------------------------------------------------------------------
Apache License
Mozilla Public License Version 2.0
1. Definitions
Either one.
------------------------------------------------------------------------
"
lfail "DOMPurify's column as Apache-2.0 only" "dompurify 3.4.17's licence column is 'Apache-2.0', not 'Apache-2.0 OR MPL-2.0 (used under Apache-2.0)'" "dompurify 3.4.17  Apache-2.0 OR MPL-2.0 (used under Apache-2.0)  " "dompurify 3.4.17  Apache-2.0  "
fresh
edit NOTICE.md "  - Source Code Form: https://crates.io/crates/dtoa-short/0.3.5
" ""
mklist "$L"; replace_in "$L" "Source Code Form: https://crates.io/crates/dtoa-short/0.3.5" "Source Code Form: crates.io"
expect_fail "an MPL-2.0 crate's source line gone (NOTICE.md's too)" "dtoa-short 0.3.5 (MPL-2.0 in deny.toml, in Cargo.lock): no source line https://crates.io/crates/dtoa-short/0.3.5" --list "$L"
lfail "the placeholder in the list" "holds the placeholder v<version>" "/K2/blob/v$VER/crates" "/K2/blob/v<version>/crates"
lfail "the list names another version" "links K2's source at v0.0.1, but this is $VER" "/K2/blob/v$VER/crates" "/K2/blob/v0.0.1/crates"
fresh
mklist "$L"
edit Cargo.lock 'name = "option-ext"
version = "0.2.0"' 'name = "option-ext"
version = "0.2.1"'
expect_fail "Cargo.lock moves an MPL-2.0 crate to a version the list doesn't name" "option-ext 0.2.1 (MPL-2.0 in deny.toml, in Cargo.lock): no source line" --list "$L"
fresh
mpl_fixture
mklist "$L"
printf 'cargo:selectors@0.99.0\tMPL-2.0\tx\n' >> "$WORK/t/scripts/brand/mpl-files.tsv"
expect_fail "an MPL row without an exact-version line in the list" "cargo:selectors@0.99.0 (scripts/brand/mpl-files.tsv line 7): no source line https://crates.io/crates/selectors/0.99.0" --list "$L"

echo "── the outputs: a shipped copy is the list the build was given ──"
fresh
mklist "$L"; replace_in "$L" "6. The app's JavaScript (its web interface)" "6. The Zen widget library's JavaScript (in the daemon)"
expect_fail "a server list for an app package (--for-app)" "is a server list (no \"6. The app's JavaScript (its web interface)\")" --list "$L" --for-app
expect_pass "the same list as a server's" --list "$L"


# A built app's resources, Tauri's _up_ layout.
app_with() { # <file for _up_/resources/third-party-notices.txt>
    rm -rf "$WORK/app"; mkdir -p "$WORK/app/_up_/resources"
    cp -R "$WORK/t/resources/notices" "$WORK/app/_up_/resources/notices"
    cp "$1" "$WORK/app/_up_/resources/third-party-notices.txt"
}
fresh
mklist "$L"; cp "$L" "$WORK/t/resources/third-party-notices.txt"
app_with "$L"
expect_pass "app resources with the generated list pass" --app "$WORK/app"
printf 'one more line\n' >> "$WORK/app/_up_/resources/third-party-notices.txt"
expect_fail "the app's copy differs from the list it was given" "differs from the list this build was given" --app "$WORK/app"
fresh
mklist "$L"; replace_in "$L" "6. The app's JavaScript (its web interface)" "6. The Zen widget library's JavaScript (in the daemon)"
cp "$L" "$WORK/t/resources/third-party-notices.txt"; app_with "$L"
expect_fail "an app package carrying a server list" "is a server list" --app "$WORK/app"
fresh
mklist "$L"; cp "$L" "$WORK/t/resources/third-party-notices.txt"
app_with "$L"
cp "$ROOT/NOTICE.md" "$WORK/app/_up_/resources/THIRD-PARTY-NOTICES.md"
expect_fail "the app also ships the .md" "also carry _up_/resources/THIRD-PARTY-NOTICES.md: nothing ships two notices files" --app "$WORK/app"
app_with "$L"
rm "$WORK/app/_up_/resources/notices/shiki-hcl-LICENSE"
expect_fail "the app without a shiki licence text" "lack _up_/resources/notices/shiki-hcl-LICENSE" --app "$WORK/app"
app_with "$L"
rm "$WORK/app/_up_/resources/third-party-notices.txt"
expect_fail "app resources without the list" "lacks _up_/resources/third-party-notices.txt" --app "$WORK/app"
fresh
mklist "$L"; replace_in "$L" "/K2/blob/v$VER/crates" "/K2/blob/v<version>/crates"; cp "$L" "$WORK/t/resources/third-party-notices.txt"
app_with "$L"
expect_fail "the release-tag placeholder in the app's copy" "holds the placeholder v<version>" --app "$WORK/app"
fresh
app_with "$WORK/t/resources/third-party-notices.txt"
expect_fail "the not-generated placeholder in the app, with no word that the build had no list" "is the placeholder (not generated): a release ships the generated list" --app "$WORK/app"
expect_pass "the placeholder in a build given no list (--placeholder-ok)" --app "$WORK/app" --placeholder-ok

# A web build's notices folder, made with the plugin's own functions (what
# its generateBundle emits).
web_build() { # [K2_NOTICES_LIST]
    rm -rf "$WORK/web"; mkdir -p "$WORK/web/notices"
    K2_NOTICES_LIST="${1:-}" node --input-type=module - "$WORK/t" "$WORK/web" <<'JS'
import { readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
const [root, out] = process.argv.slice(2)
if (!process.env.K2_NOTICES_LIST) delete process.env.K2_NOTICES_LIST
const { webNoticeFiles, noticesIndexHtml, WEB_NOTICES_DIR } = await import(join(root, 'scripts/notices/web-notices-plugin.mjs'))
const files = webNoticeFiles(root).map((f) => {
  const bytes = readFileSync(f.path)
  return { ...f, bytes, text: bytes.toString('utf8') }
})
for (const f of files) writeFileSync(join(out, WEB_NOTICES_DIR, f.name), f.bytes)
writeFileSync(join(out, WEB_NOTICES_DIR, 'index.html'), noticesIndexHtml(files))
JS
}
fresh
mklist "$L"; cp "$L" "$WORK/t/resources/third-party-notices.txt"
web_build
expect_pass "a web build with the plugin's files and the generated list passes" --web-out "$WORK/web"
grep -qF "<pre>" "$WORK/web/notices/index.html" && grep -qF "END OF THIRD-PARTY NOTICES" "$WORK/web/notices/index.html" \
    && ok "the notices page shows the whole list" || no "the notices page shows the whole list"
rm "$WORK/web/notices/shiki-bird2-SOURCE.tmLanguage.json"
expect_fail "a web build without bird2's Source Code Form" "lacks notices/shiki-bird2-SOURCE.tmLanguage.json" --web-out "$WORK/web"
web_build
cp "$ROOT/NOTICE.md" "$WORK/web/notices/THIRD-PARTY-NOTICES.md"
expect_fail "a web build that also ships the .md" "also carries notices/THIRD-PARTY-NOTICES.md" --web-out "$WORK/web"
web_build
rm "$WORK/web/notices/THIRD-PARTY-NOTICES.txt"
expect_fail "a web build without the list" "lacks notices/THIRD-PARTY-NOTICES.txt" --web-out "$WORK/web"
fresh
web_build
expect_fail "a web page that says the notices were not generated" "is the placeholder (not generated)" --web-out "$WORK/web"
expect_pass "the same page in CI's build (--placeholder-ok)" --web-out "$WORK/web" --placeholder-ok
# A release: the tree holds the placeholder again (Step 8.57), the page is
# built from the release's list (K2_NOTICES_LIST, Step 8.6).
fresh
mklist "$L"
web_build "$L"
if K2_NOTICES_LIST="$L" K2_NOTICES_ROOT="$WORK/t" bash "$CHECK" --web-out "$WORK/web" >"$WORK/out" 2>&1; then
    ok "a release's page, built from K2_NOTICES_LIST while the tree holds the placeholder, passes"
else
    no "a release's page, built from K2_NOTICES_LIST while the tree holds the placeholder, passes"; cat "$WORK/out" >&2
fi

echo "── publishing the web bundle: a page that says \"not generated\" never goes out (release.sh Step 8.6) ──"
# The publish script runs on the tree copy, --dry-run, with throwaway
# credentials and an aws stand-in that logs any call (nothing is uploaded).
pub() { # <page's list or ""> [K2_NOTICES_LIST for the check]: the publish's output in $WORK/pub.out, its exit in $PUB_RC
    mkdir -p "$WORK/t/web/loader" "$WORK/t/scripts/notices" "$WORK/stub"
    cp "$ROOT/scripts/publish-web-bundles.sh" "$ROOT/scripts/check-third-party-notices.sh" "$ROOT/scripts/require-served-zones-build-env.sh" "$WORK/t/scripts/"
    cp "$ROOT/scripts/notices/check_notices.py" "$ROOT/scripts/notices/notices.py" "$WORK/t/scripts/notices/"
    cp "$ROOT/scripts/lib/release-repo.sh" "$WORK/t/scripts/lib/"
    cp "$ROOT/web/loader/index.html" "$ROOT/web/loader/loader.js" "$WORK/t/web/loader/"
    printf '#!/bin/sh\necho "aws $*" >> "%s/aws.log"\nexit 0\n' "$WORK" > "$WORK/stub/aws"; chmod +x "$WORK/stub/aws"
    : > "$WORK/aws.log"
    web_build "$1"
    rm -rf "$WORK/t/out/web/app/$VER"; mkdir -p "$WORK/t/out/web/app/$VER"
    cp -R "$WORK/web/notices" "$WORK/t/out/web/app/$VER/notices"
    printf '<!doctype html><title>app</title>\n' > "$WORK/t/out/web/app/$VER/index.html"
    PUB_RC=0
    env PATH="$WORK/stub:$PATH" HOME="$WORK/home" R2_ENV_FILE="$WORK/none.env" R2_ACCOUNT_ID=x R2_ACCESS_KEY_ID=x \
        R2_SECRET_ACCESS_KEY=x ${2:+K2_NOTICES_LIST="$2"} bash "$WORK/t/scripts/publish-web-bundles.sh" "$VER" --dry-run \
        >"$WORK/pub.out" 2>&1 || PUB_RC=$?
}
fresh
pub ""
[ "$PUB_RC" != 0 ] && grep -qF "the web bundle's notices page is not the release's list (above): not publishing" "$WORK/pub.out" \
    && grep -qF "is the placeholder (not generated)" "$WORK/pub.out" && [ ! -s "$WORK/aws.log" ] && ! grep -q 'would upload\|\[dry-run\] aws' "$WORK/pub.out" \
    && ok "publish refuses a page that says the notices were not generated, before any upload" \
    || { no "publish refuses a page that says the notices were not generated, before any upload (exit $PUB_RC)"; cat "$WORK/pub.out" >&2; }
fresh
mklist "$L"
pub "$L"
[ "$PUB_RC" != 0 ] && grep -qF "differs from the list this build was given" "$WORK/pub.out" \
    && ok "publish refuses a page whose list isn't the one it is given (the tree holds the placeholder, no K2_NOTICES_LIST)" \
    || { no "publish refuses a page whose list isn't the one it is given (exit $PUB_RC)"; cat "$WORK/pub.out" >&2; }
fresh
mklist "$L"
pub "$L" "$L"
[ "$PUB_RC" = 0 ] && grep -qF "check-third-party-notices: ok" "$WORK/pub.out" \
    && ok "publish checks and goes on with the release's page (built from K2_NOTICES_LIST)" \
    || { no "publish checks and goes on with the release's page (exit $PUB_RC)"; cat "$WORK/pub.out" >&2; }

# release.sh Step 1.7's call: the real script, the real check.
fresh
mklist "$L"
rc=0; K2_NOTICES_ROOT="$WORK/t" bash "$ROOT/scripts/notices/third-party-notices.sh" check-list "$L" > "$WORK/out" 2>&1 || rc=$?
[ "$rc" = 0 ] && grep -qF "check-third-party-notices: ok" "$WORK/out" \
    && ok "third-party-notices.sh check-list: the release's list as the one notices file" \
    || { no "third-party-notices.sh check-list passes the list (exit $rc)"; cat "$WORK/out" >&2; }
rc=0; K2_NOTICES_ROOT="$WORK/t" bash "$ROOT/scripts/notices/third-party-notices.sh" check-list "$WORK/t/resources/third-party-notices.txt" > "$WORK/out" 2>&1 || rc=$?
[ "$rc" = 1 ] && ok "third-party-notices.sh check-list refuses the placeholder" \
    || { no "third-party-notices.sh check-list refuses the placeholder (exit $rc)"; cat "$WORK/out" >&2; }

# The server .deb and the Arch package take the placeholder only when asked
# by name, and the deb refuses before anything is built.
rm -rf "$WORK/debs"; mkdir -p "$WORK/debs/scripts" "$WORK/debs/bin"
cp "$ROOT/scripts/package-daemon-deb.sh" "$WORK/debs/scripts/"
for t in cargo dpkg dpkg-deb; do printf '#!/bin/sh\necho "%s $*" >> "%s/debs/ran.log"\nexit 1\n' "$t" "$WORK" > "$WORK/debs/bin/$t"; done
printf '#!/bin/sh\necho Linux\n' > "$WORK/debs/bin/uname"; chmod +x "$WORK/debs/bin/"*
rc=0; out="$(env -u K2_THIRD_PARTY_NOTICES -u K2_NOTICES_PLACEHOLDER_OK PATH="$WORK/debs/bin:$PATH" bash "$WORK/debs/scripts/package-daemon-deb.sh" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"FATAL: no third-party notices for this package"* ]] && [ ! -e "$WORK/debs/ran.log" ] \
    && ok "the server .deb without the release's list or K2_NOTICES_PLACEHOLDER_OK=1 stops before building" \
    || no "the server .deb without a list stops first (rc=$rc ran=$(cat "$WORK/debs/ran.log" 2>/dev/null) $out)"
grep -qF '[ -n "${K2_THIRD_PARTY_NOTICES:-}" ] || [ "${K2_NOTICES_PLACEHOLDER_OK:-0}" != 1 ] || NOTICES_PH=(--placeholder-ok)' "$ROOT/scripts/package-daemon-deb.sh" \
    && ok "the server .deb's own check takes the placeholder only with K2_NOTICES_PLACEHOLDER_OK=1" \
    || no "the server .deb's own check takes the placeholder only with K2_NOTICES_PLACEHOLDER_OK=1"
arch_package() { # <file for resources/third-party-notices.txt> [env...]: package()'s exit in $ARCH_RC
    rm -rf "$WORK/arch"; mkdir -p "$WORK/arch/src/k2/resources" "$WORK/arch/pkg" "$WORK/arch/src/cargo-target/release"
    : > "$WORK/arch/src/cargo-target/release/k2-gui"; chmod +x "$WORK/arch/src/cargo-target/release/k2-gui"
    # The base's brand copy of the shell CLI (scripts/brand/shell-copy.sh), a stub.
    mkdir -p "$WORK/arch/src/k2/scripts/brand"
    printf '#!/bin/sh\nprintf "shell cli\\n" > "$1"\n' > "$WORK/arch/src/k2/scripts/brand/shell-copy.sh"
    cp "$1" "$WORK/arch/src/k2/resources/third-party-notices.txt"; shift
    ARCH_RC=0
    env -u CARGO_TARGET_DIR "$@" bash -c '
        set -e
        . "$1"
        srcdir="$2/src"; pkgdir="$2/pkg"; pkgname=k2; log="$2/installed.log"
        install() { echo "install $*" >> "$log"; }
        ln() { echo "ln $*" >> "$log"; }
        package' _ "$ROOT/packaging/arch/PKGBUILD" "$WORK/arch" > "$WORK/arch/out" 2>&1 || ARCH_RC=$?
}
fresh
arch_package "$WORK/t/resources/third-party-notices.txt" -u K2_NOTICES_PLACEHOLDER_OK
[ "$ARCH_RC" != 0 ] && grep -qF "resources/third-party-notices.txt is the placeholder" "$WORK/arch/out" && [ ! -e "$WORK/arch/installed.log" ] \
    && ok "the Arch package refuses the placeholder before installing anything" \
    || { no "the Arch package refuses the placeholder (exit $ARCH_RC)"; cat "$WORK/arch/out" >&2; }
arch_package "$WORK/t/resources/third-party-notices.txt" K2_NOTICES_PLACEHOLDER_OK=1
[ "$ARCH_RC" = 0 ] && grep -q "THIRD-PARTY-NOTICES.txt$" "$WORK/arch/installed.log" \
    && ok "the Arch package that never leaves the machine (K2_NOTICES_PLACEHOLDER_OK=1) installs it" \
    || { no "the Arch package with K2_NOTICES_PLACEHOLDER_OK=1 (exit $ARCH_RC)"; cat "$WORK/arch/out" >&2; }
mklist "$L"
arch_package "$L" -u K2_NOTICES_PLACEHOLDER_OK
[ "$ARCH_RC" = 0 ] && grep -q "THIRD-PARTY-NOTICES.txt$" "$WORK/arch/installed.log" \
    && ok "the Arch package with the generated list installs it" \
    || { no "the Arch package with the generated list (exit $ARCH_RC)"; cat "$WORK/arch/out" >&2; }

# A built server .deb (dpkg-deb, Linux).
deb_with() { # <file for /usr/share/doc/k2-daemon/THIRD-PARTY-NOTICES.txt> [extra file]
    rm -rf "$WORK/pkg" "$WORK/k2.deb"; mkdir -p "$WORK/pkg/DEBIAN" "$WORK/pkg/usr/share/doc/k2-daemon"
    printf 'Package: k2-daemon\nVersion: %s\nArchitecture: all\nMaintainer: test <test@example.invalid>\nDescription: test\n' "$VER" > "$WORK/pkg/DEBIAN/control"
    cp "$1" "$WORK/pkg/usr/share/doc/k2-daemon/THIRD-PARTY-NOTICES.txt"
    [ -z "${2:-}" ] || cp "$2" "$WORK/pkg/usr/share/doc/k2-daemon/THIRD-PARTY-NOTICES.md"
    dpkg-deb --build --root-owner-group "$WORK/pkg" "$WORK/k2.deb" >/dev/null
}
fresh
mklist "$L"; cp "$L" "$WORK/t/resources/third-party-notices.txt"
deb_with "$L"
expect_pass "a .deb with the generated list in /usr/share/doc/k2-daemon passes" --deb "$WORK/k2.deb"
deb_with "$L" "$ROOT/NOTICE.md"
expect_fail "a .deb that also ships the .md" "also carries /usr/share/doc/k2-daemon/THIRD-PARTY-NOTICES.md" --deb "$WORK/k2.deb"
fresh
deb_with "$WORK/t/resources/third-party-notices.txt"
expect_fail "a .deb with the placeholder, not said" "is the placeholder (not generated)" --deb "$WORK/k2.deb"
expect_pass "a .deb that never leaves the machine (--placeholder-ok)" --deb "$WORK/k2.deb" --placeholder-ok

echo ""
finished=1
echo "third-party notices: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
