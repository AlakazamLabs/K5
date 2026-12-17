"""The third-party notices check: the one notices file
(THIRD-PARTY-NOTICES.txt, scripts/notices/third-party-notices.sh writes it)
holds everything it must and ships in every output. Run by
scripts/check-third-party-notices.sh; read that script's header.

The list is three things: the generated part (the crates, the JavaScript,
the bundled C code's notices), NOTICE.md as it is (section 7) and
scripts/notices/supplement.md as it is (section 8). This program checks
the two hand-kept inputs in the tree, a generated list, a shipped copy of
it, and the packaging that ships it.
"""

import glob
import importlib.util
import json
import os
import re
import subprocess
import sys

ROOT = os.environ.get("K2_NOTICES_ROOT") or os.path.abspath(os.path.join(os.path.dirname(__file__), "../.."))
HERE = os.path.dirname(os.path.abspath(__file__))
_spec = importlib.util.spec_from_file_location("notices", os.path.join(HERE, "notices.py"))
N = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(N)

SUP_REL = "scripts/notices/supplement.md"
LIST_REL = "resources/third-party-notices.txt"
OLD_MD = "resources/THIRD-PARTY-NOTICES.md"
SHIPPED_NAME = "THIRD-PARTY-NOTICES.txt"
PLACEHOLDER = "v<version>"
# A link to K2's source at a tag, under any of the release repo's names
# (notices.py's RELEASE_REPOS): --set-tag keeps the name a link has.
K2_TAG_LINK = re.compile(r"(https://github\.com/" + N.RELEASE_REPOS_RE
                         + r"/(?:blob|tree)/)(v(?:<version>|[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.]+)?))(?=/)")
# The name a required link is written under; the check takes any of them.
REPO = N.RELEASE_REPOS[0]
VERSION = re.compile(r"^[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.]+)?$")
DOMPURIFY_COLUMN = "Apache-2.0 OR MPL-2.0 (used under Apache-2.0)"


def needles(tag):
    """The lines the list must hold: the required
    lines (its check's list), its part headings as the supplement names
    them, and the MPL-2.0 crates' Source Code Form."""
    return [
        "PostgreSQL Database Management System",
        "Portions Copyright (c) 1994, The Regents of the University of California",
        "Copyright (c) 2015, Lukas Fittl",
        "Copyright (c) 2008-2018, Dave Benson and the protobuf-c authors.",
        "Copyright (C) 2012-2020 Yann Collet",
        "Copyright (c) 1983, 1995, 1996 Eric P. Allman",
        "Copyright (c) 1998 Todd C. Miller",
        "The author disclaims copyright to this source code.",
        "May you share freely, never taking more than you give.",
        "Copyright (c) 2014 The rusqlite developers",
        "Copyright (C) 1984, 1989, 1990, 2000, 2001, 2002, 2003, 2004, 2005, 2006",
        "Earlier K2 releases included libgit2.",
        "https://crates.io/crates/libgit2-sys/0.17.0+1.8.1",
        "https://github.com/libgit2/libgit2/tree/v1.8.1",
        "Written offer:",
        "LINKING EXCEPTION",
        "GNU GENERAL PUBLIC LICENSE",
        "GNU LESSER GENERAL PUBLIC LICENSE",
        "### libssh2 and OpenSSL in earlier releases",
        "Copyright (C) 2004-2007 Sara Golemon",
        "OpenSSL 3 ships no NOTICE file",
        "## libgit2 in earlier releases",
        "## Licence texts NOTICE.md points to",
        "commit `36f7e21ad757a3dacc58cf7944329da6bc1d6e96`",
        "libgit2-1.8.1-source.tar.gz",
        f"https://github.com/{REPO}/blob/{tag}/crates/k2-vault/data/public_suffix_list.dat",
        f"https://github.com/{REPO}/tree/{tag}/resources/notices/shiki-bird2-SOURCE.tmLanguage.json",
        f"https://github.com/{REPO}/tree/{tag}/resources/notices/shiki-hcl-SOURCE.tmGrammar.json",
        f"https://github.com/{REPO}/tree/{tag}/resources/notices/shiki-terraform-SOURCE.tmGrammar.json",
        "K2 uses cssparser 0.38.0 unmodified.",
        "Source Code Form: https://crates.io/crates/cssparser/0.38.0",
        "No FONTLOG is provided by the font's authors.",
        "https://publicsuffix.org/list/public_suffix_list.dat",
        "#### Mermaid's bundled dependencies",
        "K2 takes it under the **Apache License 2.0**",
        "##### Known incomplete",
    ]


def supplement_needles(tag):
    """The required lines that live in the supplement: the
    default check, with no list, holds the hand-kept file to them."""
    want = set(needles(tag))
    return [n for n in (
        "## libgit2 in earlier releases", "Earlier K2 releases included libgit2.",
        "https://crates.io/crates/libgit2-sys/0.17.0+1.8.1", "https://github.com/libgit2/libgit2/tree/v1.8.1",
        "Written offer:", "LINKING EXCEPTION", "GNU GENERAL PUBLIC LICENSE", "GNU LESSER GENERAL PUBLIC LICENSE",
        "### libssh2 and OpenSSL in earlier releases", "Copyright (C) 2004-2007 Sara Golemon", "OpenSSL 3 ships no NOTICE file",
        "commit `36f7e21ad757a3dacc58cf7944329da6bc1d6e96`", "libgit2-1.8.1-source.tar.gz",
        "## Licence texts NOTICE.md points to",
        f"https://github.com/{REPO}/blob/{tag}/crates/k2-vault/data/public_suffix_list.dat",
        "https://publicsuffix.org/list/public_suffix_list.dat", "#### Mermaid's bundled dependencies",
        "K2 takes it under the **Apache License 2.0**", "##### Known incomplete") if n in want]


def has(text, needle):
    """A needle is in text; one that links K2's source passes under any of
    the release repo's names."""
    for r in N.RELEASE_REPOS:
        p = f"https://github.com/{r}/"
        if needle.startswith(p):
            return any(f"https://github.com/{o}/{needle[len(p):]}" in text for o in N.RELEASE_REPOS)
    return needle in text


def lacks(what, needle):
    if any(needle.startswith(f"https://github.com/{r}/") for r in N.RELEASE_REPOS):
        return (f"{what} lacks: {needle} (or the same under another of the repo's names: "
                f"{' '.join(N.RELEASE_REPOS)})")
    return f"{what} lacks: {needle}"


class Check:
    def __init__(self):
        self.problems = 0

    def bad(self, msg):
        print(f"  FAIL: {msg}", file=sys.stderr)
        self.problems += 1

    def ok(self, msg):
        print(f"  ok: {msg}")


C = Check()


def read(rel_or_path):
    p = rel_or_path if os.path.isabs(rel_or_path) else os.path.join(ROOT, rel_or_path)
    with open(p, encoding="utf-8", newline="") as f:
        return f.read()


def tree_version():
    return json.loads(read("package.json"))["version"]


def line_of(text, i):
    return text.count("\n", 0, i) + 1


# ── The hand-kept inputs ────────────────────────────────────────────────

FENCE = re.compile(r"^(~~~~|```)")
BLOCK = re.compile(r"<!-- BEGIN (FILE(?: lines=(\d+)-(\d+))?|NPM|COMMENTS): ([^>]+?) -->\n~~~~text\n(.*?)~~~~\n<!-- END (?:FILE|NPM|COMMENTS) -->\n", re.S)
MARKER = re.compile(r"^<!-- IN THE GENERATED LIST: ([^>]+?) -->$", re.M)


def headings(text):
    """The markdown headings outside fenced text."""
    out, fence = [], None
    for line in text.split("\n"):
        m = FENCE.match(line)
        if fence is None and m:
            fence = m.group(1)
            continue
        if fence is not None:
            if line.strip() == fence:
                fence = None
            continue
        if re.match(r"^#{1,6} ", line):
            out.append(line)
    return out


def blocks(text):
    return list(BLOCK.finditer(text))


def check_tag(what, text, version):
    """Rule 3: no release-tag placeholder; every link to K2's source at a
    tag names this release."""
    found = 0
    if PLACEHOLDER in text:
        C.bad(f"{what} holds the placeholder {PLACEHOLDER} (line {line_of(text, text.index(PLACEHOLDER))}): "
              "a shipped notice must name a real release")
        found += 1
    for m in K2_TAG_LINK.finditer(text):
        if m.group(2) not in (PLACEHOLDER, "v" + version):
            C.bad(f"{what} line {line_of(text, m.start())} links K2's source at {m.group(2)}, but this is {version} "
                  "(release.sh Step 1 writes the tag: scripts/check-third-party-notices.sh --set-tag <version>)")
            found += 1
    return found == 0


def check_supplement():
    p = os.path.join(ROOT, SUP_REL)
    if not os.path.isfile(p):
        C.bad(f"{SUP_REL} is missing")
        return
    before = C.problems
    s = read(SUP_REL)
    for needle in supplement_needles("v" + tree_version()):
        if not has(s, needle):
            C.bad(lacks(SUP_REL, needle))
    if "<!-- BEGIN NOTICE.md -->" in s:
        C.bad(f"{SUP_REL} holds a copy of NOTICE.md: the list appends NOTICE.md itself")
    if re.search(r"^Mozilla Public License Version 2.0$", s, re.M):
        C.bad(f"{SUP_REL} holds the MPL-2.0 text: the list holds it once, in section 2")
    # Its FILE and COMMENTS blocks: the tree's bytes.
    bl = blocks(s)
    if s.count("<!-- BEGIN ") != len(bl):
        C.bad(f"{SUP_REL}: a BEGIN block is malformed (want: marker, ~~~~text, the bytes, ~~~~, <!-- END … -->)")
    covered = set()
    for m in bl:
        kind, a, b, names, body = m.group(1).split()[0], m.group(2), m.group(3), m.group(4).split(), m.group(5)
        if kind == "NPM":
            continue
        for n in names:
            covered.add(n)
            full = os.path.join(ROOT, n)
            if not os.path.isfile(full):
                C.bad(f"{SUP_REL} copies {n}, which is gone")
                continue
            if kind == "COMMENTS":
                found = re.findall(r"/\*! Bundled license information:[\s\S]*?\*/", read(full))
                if not found or body != "\n\n".join(found) + "\n":
                    C.bad(f"{SUP_REL}'s copy of {n}'s bundled licence comments differs from the file (copy them in again)")
                continue
            want = read(full)
            if a:
                want = "".join(want.splitlines(keepends=True)[int(a) - 1:int(b)])
            if not want.endswith("\n"):
                want += "\n"
            if body != want:
                C.bad(f"{SUP_REL}'s copy of {n} differs from the file (copy it in again)")
    if not bl:
        C.bad(f"{SUP_REL} has no FILE blocks")
    # Its IN THE GENERATED LIST lines: each file still there.
    for m in MARKER.finditer(s):
        for n in m.group(1).split():
            if n.startswith("npm:"):
                continue
            covered.add(n)
            if not os.path.isfile(os.path.join(ROOT, n)):
                C.bad(f"{SUP_REL} says the list carries {n}, which is gone")
    # Every licence file NOTICE.md points to is in the list.
    for line in read("NOTICE.md").splitlines():
        for seg in re.findall(r"full texts?[^|]*", line):
            for ref in re.findall(r"`([^`\s]+)`", seg):
                if ref.startswith("resources/notices/"):
                    continue
                if os.path.isfile(os.path.join(ROOT, ref)) and ref not in covered:
                    C.bad(f"NOTICE.md points to {ref}, which does not ship; copy it into {SUP_REL} (or name it there "
                          "as IN THE GENERATED LIST)")
    check_tag(SUP_REL, s, tree_version())
    check_fonts(s, covered)
    if C.problems == before:
        C.ok(f"{SUP_REL} holds the notices no package supplies, its copies the tree's bytes")


def check_fonts(s, covered):
    """Rule 4: every .pptx font family's licence and authors' files are in
    the supplement (a FILE block or an IN THE GENERATED LIST line); a family
    with no FONTLOG says so in a section that names its folder."""
    sections, cur, fence = [], None, None
    for line in s.split("\n"):
        m = FENCE.match(line)
        if fence is None and m:
            fence = m.group(1)
            if cur is not None:
                cur.append(line)
            continue
        if fence is not None:
            if line.strip() == fence:
                fence = None
            if cur is not None:
                cur.append(line)
            continue
        if re.match(r"^#{3,4} ", line):
            cur = [line]
            sections.append(cur)
        elif cur is not None:
            cur.append(line)
    sections = ["\n".join(x) for x in sections]
    fonts = os.path.join(ROOT, "crates/k2-deckrender/fonts")
    families = sorted(d for d in os.listdir(fonts) if os.path.isdir(os.path.join(fonts, d)))
    if not families:
        C.bad("crates/k2-deckrender/fonts has no font families")
    authors = re.compile(r"^(authors?|contributors|fontlog)(\.txt)?$", re.I)
    before = C.problems
    for d in families:
        rel = f"crates/k2-deckrender/fonts/{d}"
        names = sorted(os.listdir(os.path.join(fonts, d)))
        lic = [n for n in names if n in ("OFL.txt", "LICENSE")]
        if not lic:
            C.bad(f"{rel} has no OFL.txt or LICENSE beside its fonts")
        for n in lic + [n for n in names if authors.match(n)]:
            if f"{rel}/{n}" not in covered:
                C.bad(f"{rel}/{n} is not in the supplement (a FILE block, or an IN THE GENERATED LIST line)")
        if not any(n.lower().startswith("fontlog") for n in names):
            if not any(f"{rel}/" in sec and "No FONTLOG is provided by the font's authors" in sec for sec in sections):
                C.bad(f"{rel} has no FONTLOG, and no section that names it says \"No FONTLOG is provided by the font's authors\"")
    if C.problems == before:
        C.ok(f"{len(families)} .pptx font families, each with its licence and authors' files (or no FONTLOG, said)")


def mpl_rows():
    """scripts/brand/mpl-files.tsv's strict MPL-2.0 rows: [(line, item)].
    Rows under "MPL-2.0 OR" another licence are taken under the other one
    (DOMPurify: Apache-2.0) and need no source line. A tree without the file
    fails: the MPL source gate would check nothing."""
    tsv = os.path.join(ROOT, "scripts/brand/mpl-files.tsv")
    if not os.path.isfile(tsv):
        C.bad("scripts/brand/mpl-files.tsv is missing: rule 5 checks the MPL-2.0 files it lists (restore it, or move the rule with it)")
        return None
    rows = []
    for i, raw in enumerate(read(tsv).splitlines(), 1):
        if not raw.strip() or raw.lstrip().startswith("#"):
            continue
        f = raw.split("\t")
        if len(f) < 3:
            C.bad(f"scripts/brand/mpl-files.tsv line {i}: want three tab-separated fields")
            continue
        if f[1].strip() == "MPL-2.0":
            rows.append((i, f[0].strip()))
    if not rows:
        C.bad("scripts/brand/mpl-files.tsv has no MPL-2.0 row")
    return rows


def k2_links(version, path):
    return [f"https://github.com/{r}/{kind}/v{version}/{path}" for r in N.RELEASE_REPOS for kind in ("blob", "tree")]


def check_tree_rows(text, what, version):
    """Rule 5 for the rows the hand-kept inputs carry: a tree file's link at
    the release tag, an npm package's exact-version line."""
    rows = mpl_rows()
    if rows is None:
        return
    for i, item in rows:
        w = f"{item} (scripts/brand/mpl-files.tsv line {i})"
        if item.startswith("cargo:"):
            continue
        if item.startswith("npm:"):
            m = re.fullmatch(r"npm:((?:@[^/@]+/)?[^/@]+)@([^/]+)/.+", item)
            if not m:
                C.bad(f"{w}: want npm:<package>@<version>/<path or glob>")
            elif f"https://www.npmjs.com/package/{m.group(1)}/v/{m.group(2)}" not in text:
                C.bad(f"{w}: no source line https://www.npmjs.com/package/{m.group(1)}/v/{m.group(2)}")
            continue
        hits = sorted(os.path.relpath(h, ROOT) for h in glob.glob(os.path.join(ROOT, item)) if os.path.isfile(h))
        if not hits:
            C.bad(f"{w}: names no file in the tree")
        for h in hits:
            if not any(l in text for l in k2_links(version, h)):
                C.bad(f"{w}: no source line {k2_links(version, h)[1]} in {what}")


def check_sources():
    """The two hand-kept inputs, with no build: the supplement, NOTICE.md's
    links, and the MPL-2.0 rows they carry."""
    if os.path.exists(os.path.join(ROOT, OLD_MD)):
        C.bad(f"{OLD_MD} is back: the one notices file is generated (scripts/notices/supplement.md is its hand-kept part)")
    check_supplement()
    # Every section of NOTICE.md and the supplement says where it ships
    # (scripts/notices/sections.toml), so a list for part of the programs
    # leaves nothing out unseen.
    if os.path.isfile(os.path.join(ROOT, SUP_REL)):
        try:
            _rows, serrs = N.load_sections(ROOT, {"NOTICE.md": read("NOTICE.md"), SUP_REL: read(SUP_REL)})
        except SystemExit as e:
            serrs = [str(e)]
        for e in serrs:
            C.bad(e)
        if not serrs:
            C.ok("scripts/notices/sections.toml maps every section of NOTICE.md and the supplement")
    v = tree_version()
    notice = read("NOTICE.md")
    before = C.problems
    check_tag("NOTICE.md", notice, v)
    if not K2_TAG_LINK.search(notice + read(SUP_REL) if os.path.isfile(os.path.join(ROOT, SUP_REL)) else notice):
        C.bad("NOTICE.md and the supplement have no link to K2's source at a release tag (the Public Suffix List's)")
    check_tree_rows(notice + "\n" + (read(SUP_REL) if os.path.isfile(os.path.join(ROOT, SUP_REL)) else ""),
                    "NOTICE.md or the supplement", v)
    if C.problems == before:
        C.ok(f"NOTICE.md and the supplement link K2's source at v{v}, and carry the MPL-2.0 rows' source lines")


# ── A generated list ────────────────────────────────────────────────────

def units(text):
    """The list cut at its rule lines and fences: each piece one text."""
    return re.split(r"\n(?:-{72}|={72}|~~~~(?:text)?|```(?:text)?)\n", text)


def check_appendix(what, rel, text, section, everything_norm):
    """NOTICE.md or the supplement in its section, as it is: every line of
    its prose there, and every fenced block either there as it is or, being
    a text the list prints elsewhere, named instead (the list prints each
    text once; an MPL-2.0 file keeps its own lines before the text)."""
    prose, block, fence = [], [], None
    for line in text.split("\n"):
        m = FENCE.match(line)
        if fence is None and m:
            fence, block = m.group(1), []
            continue
        if fence is not None:
            if line.strip() == fence:
                body = "\n".join(block)
                if body not in section:
                    head, _sep, rest = body.partition(N.MPL_START)
                    elsewhere = (N.norm_text(N.MPL_START + rest) in everything_norm and head.strip() in section) \
                        if N.standalone_mpl(body) else N.norm_text(body) in everything_norm
                    if not elsewhere:
                        C.bad(f"{what} lacks a block of {rel} ({(block[0] if block else 'empty')[:60]}…), and prints that text nowhere")
                fence = None
            else:
                block.append(line)
            continue
        if line.strip():
            prose.append(line)
    missing = [l for l in prose if l not in section]
    for l in missing[:5]:
        C.bad(f"{what} lacks {rel}'s line: {l[:100]}")
    if len(missing) > 5:
        C.bad(f"{what} lacks {len(missing) - 5} more lines of {rel}")


APP_JS_HEADING = "6. The app's JavaScript (its web interface)"


def check_list(path, version, what=None, for_app=False):
    """A generated list (the release's, or a shipped copy): its shape, the
    required lines, NOTICE.md and the supplement as they are, the texts the
    supplement names in the generated part, one MPL-2.0 text, each combined
    licence file once, DOMPurify's column, rule 5 and the release tag."""
    what = what or path
    before = C.problems
    raw = open(path, "rb").read()
    if N.MARKER.encode() in raw:
        C.bad(f"{what} is the placeholder (not generated): a release ships the generated list")
        return False
    try:
        s = raw.decode("utf-8")
    except UnicodeDecodeError:
        C.bad(f"{what} is not UTF-8")
        return False
    lines = s.split("\n")
    if lines[0] != N.HEAD or lines[-2:] != [N.END, ""]:
        C.bad(f"{what} is not a generated list (no {N.HEAD!r} first line and {N.END!r} last line)")
        return False
    for needle in needles("v" + version):
        if not has(s, needle):
            C.bad(lacks(what, needle))
    i7 = s.find("\n7. NOTICE.md: the project's own notices, as they are\n")
    i8 = s.find("\n8. The notices no package's own files supply, as they are\n")
    if not 0 < i7 < i8:
        C.bad(f"{what} has no section 7 (NOTICE.md) and 8 (the supplement), in that order")
        return False
    everything = N.norm_text(s)
    check_appendix(what, "NOTICE.md", read("NOTICE.md"), s[i7:i8], everything)
    sup = read(SUP_REL)
    sec8 = s[i8:]
    check_appendix(what, SUP_REL, sup, sec8, everything)
    for m in blocks(sup):
        if m.group(0) not in sec8:
            C.bad(f"{what} lacks the supplement's block {m.group(1).split()[0]} {m.group(4)}")
    for m in MARKER.finditer(sup):
        for n in m.group(1).split():
            if n.startswith("npm:"):
                pkg, _sep, f = n[4:].rpartition("/")
                p = os.path.join(ROOT, "node_modules", pkg.rsplit("@", 1)[0], f)
            else:
                p = os.path.join(ROOT, n)
            if not os.path.isfile(p):
                C.bad(f"{SUP_REL} names {n}, which is not in the tree (for npm: run bun install first)")
                continue
            t = N.clean(N.decode(open(p, "rb").read())).rstrip("\n")
            if t not in s:
                C.bad(f"{what} lacks {n}'s text, which the supplement says the generated part carries")
    # The MPL-2.0 text alone once; each combined licence file once.
    alone, combined = [], []
    for u in units(s):
        if N.is_mpl_body(u):
            (combined if N.OTHER_LICENCE.search(u) else alone).append(N.norm_text(u))
    if len(alone) != 1:
        C.bad(f"{what} prints the MPL-2.0 text alone {len(alone)} times; it belongs there exactly once")
    if len(combined) != len(set(combined)):
        C.bad(f"{what} prints a combined licence file (MPL-2.0 with another licence) more than once")
    for name in ("dtoa-short", "option-ext", "Public Suffix List"):
        if name not in s:
            C.bad(f"{what} does not name {name}, an MPL-2.0 component")
    # An app package's list carries the app's JavaScript: a server list (the
    # Zen libraries only) would lose the texts the app ships.
    if for_app and f"\n{APP_JS_HEADING}\n" not in s:
        C.bad(f"{what} is a server list (no \"{APP_JS_HEADING}\"): an app package ships the app's list")
    # DOMPurify, under Apache-2.0: its column as npm.toml words it (and an
    # app's list has one to check).
    rows = list(re.finditer(r"^dompurify (\S+)  (.*?)  ", s, re.M))
    if for_app and not rows:
        C.bad(f"{what} lists no DOMPurify row: an app's list carries DOMPurify")
    for m in rows:
        if m.group(2) != DOMPURIFY_COLUMN:
            C.bad(f"{what}: dompurify {m.group(1)}'s licence column is {m.group(2)!r}, not {DOMPURIFY_COLUMN!r}")
    # The MPL-2.0 sources: deny.toml's MPL-2.0 crates at every version Cargo.lock holds,
    # and every strict MPL-2.0 row of mpl-files.tsv.
    deny = read("deny.toml")
    mpl_crates = []
    for blk in deny.split("[[licenses.exceptions]]")[1:]:
        blk = re.split(r"^\[", blk, maxsplit=1, flags=re.M)[0]
        c = re.search(r'^crate = "([^"]+)"', blk, re.M)
        a = re.search(r"^allow = \[([^\]]*)\]", blk, re.M)
        if c and a and '"MPL-2.0"' in a.group(1):
            mpl_crates.append(c.group(1))
    locked = {}
    for pkg in read("Cargo.lock").split("[[package]]")[1:]:
        n = re.search(r'^name = "([^"]+)"', pkg, re.M)
        v = re.search(r'^version = "([^"]+)"', pkg, re.M)
        src = re.search(r'^source = "([^"]+)"', pkg, re.M)
        if n and v and src and src.group(1).startswith("registry+"):
            locked.setdefault(n.group(1), []).append(v.group(1))
    for c in mpl_crates:
        for v in locked.get(c, []):
            if f"https://crates.io/crates/{c}/{v}" not in s:
                C.bad(f"{c} {v} (MPL-2.0 in deny.toml, in Cargo.lock): no source line https://crates.io/crates/{c}/{v}")
    for i, item in (mpl_rows() or []):
        m = re.fullmatch(r"cargo:([^@]+)@(.+)", item)
        if m and f"https://crates.io/crates/{m.group(1)}/{m.group(2)}" not in s:
            C.bad(f"{item} (scripts/brand/mpl-files.tsv line {i}): no source line https://crates.io/crates/{m.group(1)}/{m.group(2)}")
    check_tree_rows(s, what, version)
    check_tag(what, s, version)
    if C.problems == before:
        C.ok(f"{what} is the one notices file: every required line, NOTICE.md and the supplement as they are, "
             "one MPL-2.0 text, its MPL-2.0 items' source lines at v" + version)
    return C.problems == before


def check_shipped(copy, version, what, shown, placeholder_ok, for_app=False):
    """A shipped copy: the tree's resources/third-party-notices.txt byte for
    byte, and either the generated list (checked in full) or, where the
    build was given none and says so (--placeholder-ok), the placeholder."""
    if not os.path.isfile(copy):
        C.bad(f"{what} lacks {shown}")
        return
    got = open(copy, "rb").read()
    given = os.environ.get("K2_NOTICES_LIST") or os.path.join(ROOT, LIST_REL)
    if got != open(given, "rb").read():
        C.bad(f"{what}: its {shown} differs from the list this build was given ({given})")
        return
    if N.MARKER.encode() in got:
        if placeholder_ok:
            C.ok(f"{what} carries {shown}: the placeholder, in a build given no list (--placeholder-ok)")
        else:
            C.bad(f"{what}: its {shown} is the placeholder (not generated): a release ships the generated list")
        return
    if check_list(copy, version, f"{what}: {shown}", for_app):
        C.ok(f"{what} carries {shown}, the generated list, its links to K2's source at v{version}")


def check_app(d, placeholder_ok):
    check_shipped(os.path.join(d, "_up_", LIST_REL), tree_version(), f"app resources {d}", f"_up_/{LIST_REL}", placeholder_ok,
                  for_app=True)
    if os.path.exists(os.path.join(d, "_up_", OLD_MD)):
        C.bad(f"app resources {d} also carry _up_/{OLD_MD}: nothing ships two notices files")
    for n in sorted(os.listdir(os.path.join(ROOT, "resources/notices"))):
        src, dst = os.path.join(ROOT, "resources/notices", n), os.path.join(d, "_up_/resources/notices", n)
        if not os.path.isfile(dst) or open(src, "rb").read() != open(dst, "rb").read():
            C.bad(f"app resources {d} lack _up_/resources/notices/{n}")


def check_deb(deb, placeholder_ok):
    import tempfile
    if not os.path.isfile(deb):
        C.bad(f"{deb} does not exist")
        return
    try:
        version = subprocess.run(["dpkg-deb", "-f", deb, "Version"], check=True, capture_output=True, text=True).stdout.strip()
        tmp = tempfile.mkdtemp()
        subprocess.run(["dpkg-deb", "-x", deb, tmp], check=True)
    except (OSError, subprocess.CalledProcessError) as e:
        C.bad(f"dpkg-deb is needed to read {deb} ({e})")
        return
    check_shipped(os.path.join(tmp, "usr/share/doc/k2-daemon", SHIPPED_NAME), version, deb,
                  f"/usr/share/doc/k2-daemon/{SHIPPED_NAME}", placeholder_ok)
    if os.path.exists(os.path.join(tmp, "usr/share/doc/k2-daemon/THIRD-PARTY-NOTICES.md")):
        C.bad(f"{deb} also carries /usr/share/doc/k2-daemon/THIRD-PARTY-NOTICES.md: nothing ships two notices files")
    subprocess.run(["rm", "-rf", tmp], check=False)


def check_web(out, placeholder_ok):
    if not os.path.isdir(out):
        C.bad(f"web build folder {out} does not exist")
        return
    check_shipped(os.path.join(out, "notices", SHIPPED_NAME), tree_version(), f"web build {out}",
                  f"notices/{SHIPPED_NAME}", placeholder_ok, for_app=True)
    if os.path.exists(os.path.join(out, "notices/THIRD-PARTY-NOTICES.md")):
        C.bad(f"web build {out} also carries notices/THIRD-PARTY-NOTICES.md: nothing ships two notices files")
    shiki = sorted(n for n in os.listdir(os.path.join(ROOT, "resources/notices")) if n.startswith("shiki-"))
    if not shiki:
        C.bad("no resources/notices/shiki-* files to check")
    for n in shiki:
        p = os.path.join(out, "notices", n)
        if not os.path.isfile(p) or open(p, "rb").read() != open(os.path.join(ROOT, "resources/notices", n), "rb").read():
            C.bad(f"web build lacks notices/{n} (or it differs)")
    idx = os.path.join(out, "notices/index.html")
    if not os.path.isfile(idx):
        C.bad("web build lacks notices/index.html")
        return
    page = open(idx, encoding="utf-8").read()
    for n in [SHIPPED_NAME] + shiki:
        if f'href="{n}"' not in page:
            C.bad(f"notices/index.html does not link {n}")
    if N.MARKER in page and not placeholder_ok:
        C.bad("notices/index.html says the notices were not generated (the placeholder): a published page carries the list")


# ── The packaging, read without a build ─────────────────────────────────

def check_packaging():
    before = C.problems
    res = json.loads(read("src-tauri/tauri.conf.json"))["bundle"]["resources"]
    names = list(res) if isinstance(res, list) else list(res.keys())
    want = [f"../{LIST_REL}"] + sorted(f"../resources/notices/{n}" for n in os.listdir(os.path.join(ROOT, "resources/notices")))
    for w in want:
        if w not in names:
            C.bad(f"src-tauri/tauri.conf.json bundle.resources lacks {w}")
    if f"../{OLD_MD}" in names:
        C.bad(f"src-tauri/tauri.conf.json still bundles ../{OLD_MD}: nothing ships two notices files")
    rel = read("scripts/release.sh")
    b = re.search(r"RELEASE_COMMIT_FILES=\(\n(.*?)\n\)", rel, re.S)
    files = set(b.group(1).split()) if b else set()
    if 'bash scripts/check-third-party-notices.sh --set-tag "${VERSION}"' not in rel or not {"NOTICE.md", SUP_REL} <= files:
        C.bad(f"release: scripts/release.sh does not run --set-tag \"${{VERSION}}\" in Step 1, or RELEASE_COMMIT_FILES lacks NOTICE.md or {SUP_REL}")
    if OLD_MD in files:
        C.bad(f"release: RELEASE_COMMIT_FILES still names {OLD_MD}")
    deb = read("scripts/package-daemon-deb.sh")
    if not ('"$PROJECT_DIR/' + LIST_REL + '"' in deb and f'"$PKGROOT/usr/share/doc/k2-daemon/{SHIPPED_NAME}"' in deb
            and 'check-third-party-notices.sh" --deb "$OUT"' in deb):
        C.bad(f"server .deb: scripts/package-daemon-deb.sh does not install {LIST_REL} as /usr/share/doc/k2-daemon/{SHIPPED_NAME} (or no longer checks the built .deb)")
    pkgb = read("packaging/arch/PKGBUILD")
    if not ('"${tree}/' + LIST_REL + '"' in pkgb and '"${pkgdir}/usr/share/licenses/${pkgname}/' + SHIPPED_NAME + '"' in pkgb
            and '"${tree}"/resources/notices/*' in pkgb):
        C.bad(f"Arch package: packaging/arch/PKGBUILD does not install {LIST_REL} as /usr/share/licenses/${{pkgname}}/{SHIPPED_NAME} and resources/notices/*")
    web = read("vite.config.web.ts")
    plugin = read("scripts/notices/web-notices-plugin.mjs")
    if not ("from './scripts/notices/web-notices-plugin.mjs'" in web and "webNoticesPlugin(__dirname)" in web
            and f"'{SHIPPED_NAME}'" in plugin):
        C.bad(f"web app: vite.config.web.ts does not run webNoticesPlugin, or it does not ship {SHIPPED_NAME}")
    # The workflows that ship the app (and the daemons' release builds) make
    # the list with its JavaScript and check it.
    for wf, app in ((".github/workflows/app-linux.yml", True), (".github/workflows/arch-package.yml", True),
                    (".github/workflows/daemon-binaries.yml", False)):
        w = read(wf)
        want = "bash scripts/check-third-party-notices.sh --list resources/third-party-notices.txt" + (" --for-app" if app else "")
        if "third-party-notices.sh build " not in w or "third-party-notices.sh generate " in w or want not in w:
            C.bad(f"{wf} does not make the list with its JavaScript (third-party-notices.sh build) and check it ({want})")
    for f in ("src-tauri/tauri.conf.json", "scripts/package-daemon-deb.sh", "packaging/arch/PKGBUILD",
              "scripts/notices/web-notices-plugin.mjs", "scripts/ci/build-linux-app.sh", "scripts/lib/build-binaries.sh"):
        if OLD_MD in read(f):
            C.bad(f"{f} still names {OLD_MD}: nothing ships two notices files")
    if C.problems == before:
        C.ok(f"the app, the server .deb, the Arch package and the web build ship {LIST_REL} (as {SHIPPED_NAME}), and nothing else")


def set_tag(version):
    if not VERSION.match(version):
        C.bad(f"--set-tag: not a release version: {version!r}")
        return
    for rel in ("NOTICE.md", SUP_REL):
        s = read(rel)
        out, n = K2_TAG_LINK.subn(lambda m: m.group(1) + "v" + version, s)
        if n == 0 and rel == SUP_REL:
            C.bad(f"{rel} has no link to K2's source at a release tag")
        elif PLACEHOLDER in out:
            C.bad(f"{rel} holds {PLACEHOLDER} outside a link to K2's source")
        elif out != s:
            with open(os.path.join(ROOT, rel), "w", encoding="utf-8", newline="") as f:
                f.write(out)
    if C.problems == 0:
        C.ok(f"NOTICE.md and {SUP_REL} link K2's source at v{version}")


def check_npm():
    """The supplement's npm items: each NPM block is
    node_modules' file byte for byte, and each npm IN THE GENERATED LIST
    line names a package bun.lock pins and node_modules holds at that
    version, with the file. No npm item at all is a failure: the step
    would check nothing."""
    s = read(SUP_REL)
    lock = read("bun.lock")
    items = 0
    for m in blocks(s):
        if m.group(1) != "NPM":
            continue
        items += 1
        pkg_ver, fname = m.group(4).split()
        pkg, ver = pkg_ver.rsplit("@", 1)
        if f'"{pkg}@{ver}"' not in lock:
            C.bad(f"bun.lock no longer pins {pkg}@{ver} (copy the new version's {fname} in)")
            continue
        d = os.path.join(ROOT, "node_modules", pkg)
        try:
            got = json.load(open(os.path.join(d, "package.json")))["version"]
            want = read(os.path.join(d, fname))
        except OSError as e:
            C.bad(f"{pkg}: {e} (run bun install first)")
            continue
        if got != ver or m.group(5) != (want if want.endswith("\n") else want + "\n"):
            C.bad(f"{SUP_REL}'s copy of {pkg}/{fname} differs from node_modules")
    for m in MARKER.finditer(s):
        for n in m.group(1).split():
            if not n.startswith("npm:"):
                continue
            items += 1
            pkg_ver, _sep, fname = n[4:].rpartition("/")
            pkg, ver = pkg_ver.rsplit("@", 1)
            if f'"{pkg}@{ver}"' not in lock:
                C.bad(f"bun.lock no longer pins {pkg}@{ver}, which {SUP_REL} names")
                continue
            d = os.path.join(ROOT, "node_modules", pkg)
            try:
                got = json.load(open(os.path.join(d, "package.json")))["version"]
            except (OSError, ValueError, KeyError) as e:
                C.bad(f"{pkg}: node_modules has no package.json version ({e}; run bun install first)")
                continue
            if got != ver:
                C.bad(f"node_modules holds {pkg} {got}, {SUP_REL} names {ver}")
            elif not os.path.isfile(os.path.join(d, fname)):
                C.bad(f"node_modules' {pkg} {ver} has no {fname}, which {SUP_REL} names")
    if items == 0:
        C.bad(f"{SUP_REL} has no npm item: the --npm step would check nothing")
    if C.problems == 0:
        C.ok(f"{SUP_REL}'s {items} npm item(s) are bun.lock's and node_modules' at that version")


def main(argv):
    mode = argv[0] if argv else ""
    rest = argv[1:]
    ph = "--placeholder-ok" in rest
    rest = [a for a in rest if a != "--placeholder-ok"]
    if mode == "":
        check_sources()
        check_packaging()
    elif mode == "--list" and len(rest) in (1, 2) and rest[1:] in ([], ["--for-app"]):
        check_sources()
        check_list(rest[0], tree_version(), for_app=rest[1:] == ["--for-app"])
    elif mode == "--app" and len(rest) == 1:
        check_app(rest[0], ph)
    elif mode == "--deb" and len(rest) == 1:
        check_deb(rest[0], ph)
    elif mode == "--web-out" and len(rest) == 1:
        check_web(rest[0], ph)
    elif mode == "--npm" and not rest:
        check_npm()
    elif mode == "--set-tag" and len(rest) == 1:
        set_tag(rest[0])
    else:
        print("usage: scripts/check-third-party-notices.sh [--list FILE | --npm | --set-tag <version> | "
              "--web-out <dir> | --deb <file.deb> | --app <resources dir>] [--placeholder-ok]", file=sys.stderr)
        return 2
    if C.problems:
        print(f"check-third-party-notices: {C.problems} problem(s)", file=sys.stderr)
        return 1
    print("check-third-party-notices: ok")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
