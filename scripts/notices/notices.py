#!/usr/bin/env python3
"""The third-party notices: cargo-about's per-crate JSON in, one plain-text
list out. scripts/notices/third-party-notices.sh runs it; read that
script's header for the whole flow.

  notices.py about-toml <deny.toml> <out>
      cargo-about's config, from deny.toml (the one allowlist): `accepted`
      is [licenses] allow, each [[licenses.exceptions]] crate gets its own
      `accepted`, `targets` is [graph] targets, dev-dependencies are left
      out (graph.exclude-dev), build-time dependencies stay (as in
      cargo-deny), K2's own unpublished crates are skipped (private), and
      no built-in workaround is on (each one fetches from the network).
  notices.py merge --root <repo> --about-version <v> --out <file>
                   [--report <file>] [--plan <file>] [--clarify <dir>]
                   <name>=<cargo-about.json>...
      merge one cargo-about JSON per shipped crate into one list, each
      crate once; gate it; add every licence, copyright and NOTICE file
      each package ships, verbatim; for a crate that
      ships none, the checked-in upstream files (scripts/notices/clarify),
      the licence option that needs no copyright line, or
      the Cargo authors; add the recorded exceptions, then NOTICE.md and
      scripts/notices/supplement.md as they are (sections 7 and 8: one
      notices file); render the plain text to <file>. --plan writes the
      crates that need an upstream file (clarify.py reads it).
  notices.py placeholder
      print the committed placeholder (resources/third-party-notices.txt).
  notices.py check-placeholder <file>
      the file is exactly the placeholder: what git holds (never a real list).
  notices.py check-release <notices> [--asset <file>] [--embedded <bin>]...
      the release's list is a generated one (not the placeholder), the
      asset beside the release is byte-identical to it, and each named
      binary holds it compressed (scripts/notices/rust/): every copy
      decompresses to its bytes, none to the placeholder.
  notices.py embed-blob <file> <out>
      the compressed copy a build embeds for <file> (tests).

The gate (merge exits 1, naming every crate): a crate with no licence
expression, a crate no licence text covers, a licence that is neither on
the allowlist nor the crate's own recorded exception, a LicenseRef, a
crate that ships no licence file and has no checked-in upstream one (and
no option that needs none), or a final text holding the placeholder's
marker or a second end line.

Plain text only: control characters (escape sequences) are replaced, and
the app shows the list as preformatted text, never as markup.
"""

import hashlib
import json
import os
import pathlib
import re
import sys
import tomllib

# One module whether run as the script or imported: npm_notices.py imports
# `notices`, and the renderers' Verbatim marks must be one class (else the
# JavaScript half's upstream texts would read as our own text).
if __name__ == "__main__":
    sys.modules.setdefault("notices", sys.modules["__main__"])

# The placeholder's marker. Never in a generated list; the release check
# refuses any binary or file that holds it.
MARKER = "THIRD-PARTY-NOTICES-PLACEHOLDER:not-generated"

PLACEHOLDER = f"""Third-party notices: not generated in this build.

Release builds replace this text with the generated list: every
third-party crate in the shipped programs, once, with its licence and a
link to its source; the full text of each licence, with each crate's own
copyright lines; and the NOTICE files the crates ship. A release refuses
to ship this placeholder.

{MARKER}
"""

# The first and last lines of every generated list.
HEAD = "THIRD-PARTY NOTICES"
END = "END OF THIRD-PARTY NOTICES"

RULE = "=" * 72
THIN = "-" * 72


class Verbatim(str):
    """A text the list carries verbatim from upstream: a licence, copyright
    or NOTICE file a crate or package ships, a checked-in upstream file, a
    licence's standard text. The renderers mark each one so, and only so;
    everything else in the list is ours (templated lines, notes, NOTICE.md's
    font sections) and is checked for our internal words."""


# The words of our licence process, which a public notices file never
# carries outside a verbatim upstream text (where a licence's own
# "Interpretation of Sections 15 and 16" stays as it is): a ruling, what is
# pending, an interpretation, who signed off, a card number.
# Case-insensitive; matched on each run of our own lines joined, so a phrase
# wrapped over two lines is found too. Names are scripts/private-docs-gate.sh's
# job: its list is kept outside this repository.
INTERNAL_WORDS = re.compile(
    r"\b(?:ruling|pending|interpretation)|\bsigned[\s-]+off\s+by\b|\bcards?\s+#\s*\d",
    re.IGNORECASE,
)

# An email address stays out of our own text too, but for the two a list must
# give: a Cargo author's, in the copyright line made from the package's
# authors, and the one to ask for source. (name@1.2.3 is a package.)
EMAIL = re.compile(r"[\w.+-]+@(?!\d+\.\d)[\w-]+(?:\.[\w-]+)*\.[a-z]{2,}(?![\w/])", re.IGNORECASE)
EMAIL_STAYS = re.compile(r"^\s*Copyright \(c\) the \S+ authors \(|\bto ask, write to |\bask: ", re.IGNORECASE)


def verbatim_spans(out):
    """[(first, last)] 1-based line numbers of the Verbatim elements of
    `out`, as "\n".join(out) lays them out."""
    spans, line = [], 1
    for el in out:
        n = el.count("\n") + 1
        if isinstance(el, Verbatim):
            spans.append((line, line + n - 1))
        line += n
    return spans


def internal_words(text, spans):
    """[(line number, word, the line)] for every internal word in the lines
    of `text` outside `spans` (the verbatim upstream texts)."""
    lines = text.split("\n")
    inside = [False] * (len(lines) + 2)
    for a, b in spans:
        for i in range(a, b + 1):
            if 0 < i <= len(lines):
                inside[i] = True
    found, run = [], []

    def flush():
        if not run:
            return
        joined = "\n".join(lines[i - 1] for i in run)
        starts = []
        at = 0
        for i in run:
            starts.append(at)
            at += len(lines[i - 1]) + 1
        for m in INTERNAL_WORDS.finditer(joined):
            k = max(j for j, st in enumerate(starts) if st <= m.start())
            found.append((run[k], m.group(0), lines[run[k] - 1]))
        for i in run:
            if not EMAIL_STAYS.search(lines[i - 1]):
                found.extend((i, m.group(0), lines[i - 1]) for m in EMAIL.finditer(lines[i - 1]))
        run.clear()

    for i in range(1, len(lines) + 1):
        if inside[i]:
            flush()
        else:
            run.append(i)
    flush()
    return found

# Control characters but tab, new line and form feed (licence texts put
# form feeds between pages; they stay as they are). The rest are dropped:
# an escape sequence must never reach a terminal.
CONTROL = re.compile(r"[\x00-\x08\x0b\x0d-\x1f\x7f-\x9f]")


def die(msg):
    print(f"notices: {msg}", file=sys.stderr)
    sys.exit(1)


def clean(text):
    """Plain text: LF line ends, no control characters but tab, new line
    and form feed, no trailing spaces or tabs, one new line at the end."""
    text = text.replace("\r\n", "\n").replace("\r", "\n").replace("\ufeff", "")
    text = CONTROL.sub("", text)
    lines = [line.rstrip(" \t") for line in text.split("\n")]
    while lines and not lines[0]:
        lines.pop(0)
    while lines and not lines[-1]:
        lines.pop()
    return "\n".join(lines) + "\n"


def decode(raw):
    """A file's text: UTF-8, or Latin-1 for a file that isn't valid UTF-8
    (every byte is a character there, so nothing is replaced)."""
    try:
        return raw.decode("utf-8")
    except UnicodeDecodeError:
        return raw.decode("latin-1")


def toml_str(s):
    return json.dumps(s)


# ── about.toml ───────────────────────────────────────────────────────────


def about_toml(deny_path):
    deny = tomllib.loads(pathlib.Path(deny_path).read_text())
    lic = deny.get("licenses", {})
    allow = lic.get("allow") or die(f"{deny_path}: no [licenses] allow")
    targets = deny.get("graph", {}).get("targets") or die(f"{deny_path}: no [graph] targets")
    if deny.get("graph", {}).get("exclude-dev") is not True:
        die(f"{deny_path}: [graph] exclude-dev is not true; the notices leave dev-dependencies out as the gate does")
    # The same set as deny.toml's allow, in cargo-about's order of
    # preference: the licences that need no copyright line of their own
    # first, so a dual-licensed crate that ships no licence file is listed
    # under one of them. Every file a crate ships is in the list verbatim
    # whichever licence is chosen.
    prefer = [a for a in NO_NOTICE if a in allow] + [a for a in allow if a not in NO_NOTICE]
    out = [
        "# Generated by scripts/notices/notices.py about-toml from deny.toml.",
        "# Never committed, never edited: change deny.toml.",
        f"accepted = [{', '.join(toml_str(a) for a in prefer)}]",
        f"targets = [{', '.join(toml_str(t) for t in targets)}]",
        "ignore-dev-dependencies = true",
        "ignore-build-dependencies = false",
        "ignore-transitive-dependencies = false",
        "workarounds = []",
        "private = { ignore = true }",
    ]
    seen = set()
    for e in lic.get("exceptions", []):
        crate, extra = e.get("crate"), e.get("allow")
        if not crate or not extra or crate in seen:
            die(f"{deny_path}: a [[licenses.exceptions]] entry without crate and allow, or twice: {e!r}")
        seen.add(crate)
        out += ["", f"[{toml_str(crate)}]", f"accepted = [{', '.join(toml_str(a) for a in extra)}]"]
    return "\n".join(out) + "\n"


# ── merge ────────────────────────────────────────────────────────────────


def crate_key(pkg):
    src = pkg.get("source") or "path"
    return (pkg["name"], pkg["version"], src)


def crate_dir(pkg):
    return pathlib.Path(pkg["manifest_path"]).parent


def link(pkg):
    src = pkg.get("source") or ""
    # A partner's list names no repository of the Alakazam-211 organisation
    # (the kits' rows name none either): such a crate is named
    # by its crates.io page, or as a path crate in the program's source.
    ours = PARTNER_CLI and K2_ORG_LINK.search(pkg.get("repository") or "")
    if pkg.get("repository") and not ours:
        return pkg["repository"]
    if src.startswith("registry+https://github.com/rust-lang/crates.io-index") or src.startswith("sparse+https://index.crates.io"):
        return f"https://crates.io/crates/{pkg['name']}/{pkg['version']}"
    if src.startswith("git+"):
        return src[4:]
    if pkg.get("homepage") and not (PARTNER_CLI and K2_ORG_LINK.search(pkg["homepage"])):
        return pkg["homepage"]
    return "in this program's source (a path crate)"


def lic_ids(expr):
    """The licence ids in an SPDX expression (WITH exceptions kept on)."""
    expr = re.sub(r"\s+WITH\s+", " WITH ", expr.strip())
    parts = re.split(r"\s+(?:AND|OR)\s+|[()]", expr)
    return [p.strip() for p in parts if p.strip()]


def load_runs(pairs):
    runs = []
    for pair in pairs:
        name, sep, path = pair.partition("=")
        if not sep or not name or not path:
            die(f"a run is <name>=<cargo-about.json>, not {pair!r}")
        try:
            doc = json.loads(pathlib.Path(path).read_text())
        except (OSError, json.JSONDecodeError) as e:
            die(f"{name}: cargo-about's JSON does not read ({path}): {e}")
        for key in ("licenses", "crates"):
            if not isinstance(doc.get(key), list):
                die(f"{name}: cargo-about's JSON has no {key} list ({path})")
        runs.append((name, doc))
    if not runs:
        die("no cargo-about runs given")
    return runs


def merge(runs, deny):
    allow = set(deny.get("licenses", {}).get("allow", []))
    exceptions = {}
    for e in deny.get("licenses", {}).get("exceptions", []):
        exceptions.setdefault(e["crate"], set()).update(e["allow"])

    crates = {}  # key -> {pkg, expr, programs:set}
    texts = {}  # (id, text) -> {id, name, text, from:(key, relpath)|None, used:set(keys)}
    own = set()  # crates cargo-about found a licence file of their own for
    for name, doc in runs:
        for c in doc["crates"]:
            pkg = c["package"]
            key = crate_key(pkg)
            entry = crates.setdefault(key, {"pkg": pkg, "expr": c.get("license", "Unknown"), "programs": set()})
            entry["programs"].add(name)
            if entry["expr"] != c.get("license", "Unknown"):
                die(f"{pkg['name']} {pkg['version']}: two runs disagree on its licence ({entry['expr']!r}, {c.get('license')!r})")
        for lic in doc["licenses"]:
            text = clean(lic.get("text") or "")
            tkey = (lic["id"], text)
            t = texts.setdefault(tkey, {"id": lic["id"], "name": lic.get("name") or lic["id"], "text": text, "from": None, "used": set()})
            for u in lic.get("used_by", []):
                pkg = u["crate"]
                key = crate_key(pkg)
                t["used"].add(key)
                if lic.get("source_path"):
                    own.add(key)
                if t["from"] is None and lic.get("source_path"):
                    try:
                        rel = os.path.relpath(lic["source_path"], crate_dir(pkg))
                    except ValueError:
                        rel = os.path.basename(lic["source_path"])
                    if rel.startswith(".."):
                        rel = os.path.basename(lic["source_path"])
                    t["from"] = (key, rel.replace(os.sep, "/"))

    errs = []
    covered = {}
    for t in texts.values():
        for key in t["used"]:
            covered.setdefault(key, set()).add(t["id"])
        if not t["text"].strip():
            errs.append(f"the {t['id']} text used by {', '.join(sorted(k[0] for k in t['used']))} is empty")
    for key, c in sorted(crates.items()):
        label = f"{key[0]} {key[1]}"
        if c["expr"] in ("Unknown", "", None):
            errs.append(f"{label}: no licence expression (no `license` in its manifest and none found in its files)")
            continue
        ids = covered.get(key)
        if not ids:
            errs.append(f"{label} ({c['expr']}): no licence text covers it")
            continue
        for lid in sorted(ids):
            if lid.startswith("LicenseRef-"):
                errs.append(f"{label}: {lid} is not an SPDX licence; a clarification and a licence ruling come first")
            elif lid not in allow and lid not in exceptions.get(key[0], set()):
                errs.append(f"{label}: {lid} is not on deny.toml's allowlist nor a recorded exception for this crate")
    for key in covered:
        if key not in crates:
            errs.append(f"{key[0]} {key[1]}: a licence text names it, but no run lists the crate")
    # One text per licence and normalised body (white space and rules
    # apart, the same text): its users merged, the first one's file kept.
    merged = {}
    for tkey, t in sorted(texts.items(), key=lambda kv: (kv[0][0], kv[1]["from"] is None, kv[0][1])):
        mkey = (t["id"], mpl_norm(t["text"]) if is_mpl_body(t["text"]) else norm_text(t["text"]))
        if mkey in merged:
            merged[mkey]["used"] |= t["used"]
        else:
            merged[mkey] = t
    texts = {(t["id"], t["text"]): t for t in merged.values()}
    return crates, texts, own, errs


# ── One text once (the MPL-2.0 text) ─────

# The first line of the Mozilla Public License 2.0 text.
MPL_START = "Mozilla Public License Version 2.0"
# Another licence in the same file: a combined licence file (DOMPurify's
# Apache-2.0 OR MPL-2.0) stays whole.
OTHER_LICENCE = re.compile(r"^\s*Apache License\s*$|Permission is hereby granted, free of charge|"
                           r"Redistribution and use in source and binary forms|Permission to use, copy, modify, and", re.M)


def norm_text(text):
    """A text's body for comparing: no white space, rules or case (an
    MPL-2.0 text compares by mpl_norm)."""
    return re.sub(r"[\s\-=_*#~]+", "", text).lower()


MPL_SECTION_1 = re.compile(r"^\s*1\.\s+Definitions\s*$", re.M)


def mpl_norm(text):
    """The MPL-2.0 text's terms for comparing: from
    its first line on, with white space, markdown (headings, rules,
    emphasis, line-break backslashes) and the http/https of mozilla.org
    links set aside. A real difference in its words stays a difference."""
    i = text.find(MPL_START)
    body = text[i:] if i >= 0 else text
    body = re.sub(r"https?://", "://", body).replace("\\", "")
    return re.sub(r"[\s\-=_*#~`>]+", "", body).lower()


def is_mpl_body(text):
    return MPL_START in text and bool(MPL_SECTION_1.search(text))


def standalone_mpl(text):
    """The MPL-2.0 text alone (perhaps under a copyright line), not a
    combined licence file."""
    return is_mpl_body(text) and not OTHER_LICENCE.search(text)


def combined_mpl(text):
    return is_mpl_body(text) and bool(OTHER_LICENCE.search(text))


class Once:
    """Every whole text the list prints, once: a later identical text (by
    its normalised body) names where it is instead; the MPL-2.0 text alone
    is printed once, and a later file that is that text under its own
    copyright lines keeps those lines and names the one copy. A combined
    licence file stays whole."""

    def __init__(self):
        self.seen = {}
        self.mpl = None  # (normalised body, where)

    def emit(self, where, text):
        n = norm_text(text)
        if n in self.seen:
            return wrap(f"The same text as {self.seen[n]}, above.") + [""]
        if standalone_mpl(text):
            head, _sep, body = text.partition(MPL_START)
            body_n = mpl_norm(MPL_START + body)
            if self.mpl is None:
                self.mpl = (body_n, where)
            elif body_n == self.mpl[0]:
                self.seen[n] = where
                out = [Verbatim(head.rstrip("\n")), ""] if re.search(r"\w", head) else []
                return out + wrap(f"Then the Mozilla Public License 2.0 text, printed once in this list: "
                                  f"{self.mpl[1]}.") + [""]
        self.seen[n] = where
        return [Verbatim(text.rstrip("\n")), ""]


SECTIONS = "scripts/notices/sections.toml"
# The project's own brands (never the literal "k2"): K2 and,
# after the rename, K5. Their lists are the project's own: the public-only
# sections (the libgit2 offer), K2's source links, no source contact. Every
# other brand is a partner's.
OWN_BRANDS = ("k2", "k5", "k5-preview")
# The headings sections.toml maps, per appendix (deeper ones belong to the
# section above them).
MAPPED_LEVELS = {"NOTICE.md": (2,), "scripts/notices/supplement.md": (2, 3)}


class Scope:
    """Which programs a list is for, and for whom: `dirs` the tree folders
    of the path crates its programs reach (None: everything), `app` the
    desktop app or the web build in it, `public` the public (k2) brand's
    list, `partner` a partner brand's product name (None for k2) with its
    source contact."""

    def __init__(self, dirs=None, app=True, brand="k2", product="K2", contact=None):
        self.dirs, self.app, self.public = dirs, app, brand in OWN_BRANDS
        self.partner = None if brand in OWN_BRANDS else product
        self.contact = contact

    def ships(self, where):
        for w in where:
            if w == "all" or (w == "public" and self.public) or (w == "app" and self.app):
                return True
            if w not in ("all", "public", "app") and (self.dirs is None or any(d == w or d.startswith(w.rstrip("/") + "/") for d in self.dirs)):
                return True
        return False

    def ships_path(self, rel):
        """A file in the tree: under a crate this list's programs reach, or
        the app's own resources and sources."""
        if self.dirs is None:
            return True
        if rel.startswith(("resources/", "src/")):
            return self.app
        return any(rel == d or rel.startswith(d + "/") for d in self.dirs)


def section_headings(text, levels):
    """[(line index, heading)] of the headings at these levels, outside fences."""
    out, fence = [], None
    for i, line in enumerate(text.split("\n")):
        if fence is None and (line.startswith("~~~~") or line.startswith("```")):
            fence = "~~~~" if line.startswith("~~~~") else "```"
            continue
        if fence is not None:
            if line.strip() == fence:
                fence = None
            continue
        m = re.match(r"^(#{1,6}) ", line)
        if m and len(m.group(1)) in levels:
            out.append((i, line))
    return out


def row_matches_heading(row, h):
    """A row names a heading whole, or (prefix = true) its start, the rest
    after a space: a new section never borrows a row by sharing its first
    word."""
    head = row.get("heading", "\0")
    if h == head:
        return True
    return bool(row.get("prefix")) and h.startswith(head) and h[len(head):len(head) + 1] == " "


def load_sections(root, texts):
    """sections.toml's rows, and the gate's findings: every mapped heading
    of each appendix has exactly one row, and every row names a heading."""
    p = pathlib.Path(root) / SECTIONS
    if not p.is_file():
        die(f"{SECTIONS} is missing: every section of NOTICE.md and the supplement says where it ships there")
    rows = tomllib.loads(p.read_text()).get("section", [])
    errs = []
    for r in rows:
        for k in ("file", "heading", "ships"):
            if k not in r:
                errs.append(f"{SECTIONS}: a row without {k}: {r!r}")
    used = set()
    for rel, text in texts.items():
        for _i, h in section_headings(text, MAPPED_LEVELS[rel]):
            hits = [n for n, r in enumerate(rows) if r.get("file") == rel and row_matches_heading(r, h)]
            if not hits:
                errs.append(f"{rel}: the section {h!r} has no row in {SECTIONS} (say where it ships)")
            elif len(hits) > 1:
                errs.append(f"{rel}: the section {h!r} matches {len(hits)} rows in {SECTIONS}")
            used.update(hits)
    for r in rows:
        for w in r.get("ships", []):
            if w not in ("all", "app", "public") and not (pathlib.Path(root) / w / "Cargo.toml").is_file():
                errs.append(f"{SECTIONS}: {r.get('heading')!r} ships with {w!r}, which is no folder holding a Cargo.toml")
    for n, r in enumerate(rows):
        if n not in used and "heading" in r:
            errs.append(f"{SECTIONS}: no section of {r.get('file')} starts {r['heading']!r} (remove the row, or fix it)")
    return rows, errs


def psl_partner_text(root, chunk, contact):
    """The Public Suffix List's section for a partner's list: its upstream
    Source Code Form at the commit this release embeds, that it is included
    unmodified, and the partner's contact for a copy; the header's licence
    lines as the section holds them."""
    block = re.search(r"<!-- BEGIN FILE[^:]*: (\S*public_suffix_list\.dat) -->\n.*?<!-- END FILE -->", chunk, re.S)
    if not block:
        die("the supplement's Public Suffix List section has no FILE block of the list's header")
    rel = block.group(1)
    psl = (pathlib.Path(root) / rel).read_text()
    ver = re.search(r"^// VERSION: (\S+)", psl, re.M)
    com = re.search(r"^// COMMIT: ([0-9a-f]{40})", psl, re.M)
    if not ver or not com:
        die(f"{rel} has no VERSION and COMMIT lines: the partner's source pointer needs them")
    return (f"### Public Suffix List (MPL-2.0)\n\n"
            f"The vault embeds `{rel}`, the Public\n"
            f"Suffix List version {ver.group(1)}, with its header. The file is included\n"
            f"unmodified, and it is its own Source Code Form, at the upstream commit\n"
            f"this release embeds:\n\n"
            f"- {psl_upstream_link(com.group(1))}\n"
            f"  (about the list: https://publicsuffix.org/)\n\n"
            f"For a copy of the file as this release ships it, ask: {contact}\n\n"
            f"The Mozilla Public License 2.0 text is in section 2 of this list, once.\n"
            f"The list's header's licence lines:\n\n{block.group(0)}\n")


def psl_upstream_link(commit):
    return f"https://github.com/publicsuffix/list/blob/{commit}/public_suffix_list.dat"


def scope_appendix(rel, text, rows, scope, root, left_out):
    """The appendix as this list carries it: the sections its programs
    ship (the text before the first heading always), a partner's own text
    where sections.toml says so."""
    lines = text.rstrip("\n").split("\n")
    heads = section_headings(text, MAPPED_LEVELS[rel])
    if not heads:
        return text
    out = ["\n".join(lines[:heads[0][0]])]
    if scope.partner and rel == "NOTICE.md":
        # K2's name and line stay out; the copyright of the code stays in.
        cr = re.search(r"^Copyright [0-9 -]+ Alakazam Labs\.$", out[0], re.M)
        if not cr:
            die("NOTICE.md's opening lines have no copyright line (Copyright <years> Alakazam Labs.)")
        out = [f"# NOTICE\n\nThese programs are built from code {cr.group(0)[0].lower()}{cr.group(0)[1:]} "
               "It is under the MIT License:\n\n~~~~text\n" + partner_mit_text(root, cr.group(0)) + "~~~~\n"]
    for n, (i, h) in enumerate(heads):
        end = heads[n + 1][0] if n + 1 < len(heads) else len(lines)
        chunk = "\n".join(lines[i:end])
        row = next(r for r in rows if r["file"] == rel and row_matches_heading(r, h))
        if not scope.ships(row["ships"]):
            left_out.append(f"{rel}: {h}")
            continue
        if scope.partner and row.get("partner") == "psl":
            chunk = psl_partner_text(root, chunk, scope.contact)
        elif scope.partner and row.get("partner") == "neutral":
            # K2's own words, its files included: the partner's name.
            chunk = neutral(chunk, scope.partner)
        elif scope.partner and row.get("partner") == "zen-mit":
            chunk = zen_partner_text(chunk)
        out.append(chunk)
    if scope.partner:
        # Its opening: no Contents line for a section left out, and nothing
        # about the checks' comments, which a partner's list doesn't carry.
        gone = [x.split(": ", 1)[1].lstrip("# ") for x in left_out if x.startswith(f"{rel}: ## ")]
        out[0] = "\n".join(line for line in out[0].split("\n")
                            if not any(line == f"- {g}" or line.startswith(f"- {g} ") for g in gone))
        out[0] = ABOUT_THE_COMMENTS.sub(NO_TEXT_UNDER_IT, out[0])
    return "\n".join(out).rstrip("\n") + "\n"


# The MIT License's own words (its standard text), for a partner's copy
# when LICENSE.md says something brand-specific.
MIT_BODY = """Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
"""
MIT_PERMISSION = ("Permission is hereby granted, free of charge, to any person obtaining a copy",
                  "The above copyright notice and this permission notice shall be included in all")


def partner_mit_text(root, copyright_line):
    """The full MIT licence of the code a partner's programs are built from
    (the copyright line and the permission notice; the
    opening line alone doesn't meet MIT). LICENSE.md as it is when it names
    no brand; else the MIT text under "Copyright (c) <years> Alakazam Labs",
    nothing brand-specific."""
    p = pathlib.Path(root) / "LICENSE.md"
    if not p.is_file():
        die("LICENSE.md is missing: a partner's list carries the MIT licence of the code it is built from")
    text = p.read_text()
    if re.search(r"\bK[0-9]\b", text):
        years = re.search(r"Copyright ([0-9 -]+) Alakazam Labs", copyright_line).group(1).strip()
        return f"MIT License\n\nCopyright (c) {years} Alakazam Labs\n\n{MIT_BODY}"
    return text if text.endswith("\n") else text + "\n"


def zen_partner_text(chunk):
    """The Zen library's section for a partner's list: each of K2's own
    widget libraries' licence files (src/renderer/zen-lib/k2-*) becomes the
    MIT text under the copyright line it carries (Alakazam Labs), with
    nothing brand-specific."""
    def repl(m):
        lib = m.group(1)
        cr = re.search(r"^Copyright \(c\) ([0-9 -]+) Alakazam Labs$", m.group(2), re.M)
        if not cr:
            die(f"the supplement's licence file of {lib} has no \"Copyright (c) <years> Alakazam Labs\" line")
        return (f"`{lib}`: Alakazam Labs's own code, under the MIT License.\n\n~~~~text\nMIT License\n\n"
                f"Copyright (c) {cr.group(1).strip()} Alakazam Labs\n\n{MIT_BODY}~~~~")
    return re.sub(r"<!-- BEGIN FILE: (src/renderer/zen-lib/k2-[^/ ]+)/LICENSE\.txt -->\n~~~~text\n(.*?)~~~~\n<!-- END FILE -->",
                  repl, chunk, flags=re.S)


# A partner's list never names K2 or K5 (case aside, not as part of a name
# or path such as k2-mpc-base) nor links the Alakazam-211 or AlakazamLabs
# organisations or the k2.dev and k5.dev sites, in any text, verbatim ones
# too, but the lines scripts/notices/partner-allow.toml lets through, each
# an upstream text that must ship as it is.
K2_WORD = re.compile(r"(?<![\w/.:-])K[25](?![\w:-])", re.I)
# The org's name is a link with a path after it or without one
# (github.com/AlakazamLabs); an address at its site (alakazamlabs.com) is not.
K2_ORG_LINK = re.compile(r"alakazam-211/|(?<![\w-])alakazamlabs(?![\w-]|\.\w)", re.I)
K2_SITE = re.compile(r"(?<![\w-])k[25]\.dev(?![\w-])", re.I)
PARTNER_ALLOW = "scripts/notices/partner-allow.toml"


def partner_leaks(root, text):
    """[(line number, what, line)] for a partner's list's lines that name K2
    or K5, or link Alakazam-211, AlakazamLabs, k2.dev or k5.dev, but the
    allowed ones (which may link, never name), and those that hold one of
    K2's internal names or paths or the checks' comments (no line may)."""
    p = pathlib.Path(root) / PARTNER_ALLOW
    rows = tomllib.loads(p.read_text()).get("allow", []) if p.is_file() else []
    for r in rows:
        if not r.get("reason") or not (r.get("text") or r.get("pattern")):
            die(f"{PARTNER_ALLOW}: every entry has a text or a pattern, and its reason: {r!r}")
    texts = [r["text"] for r in rows if r.get("text")]
    pats = [re.compile(r["pattern"]) for r in rows if r.get("pattern")]
    out = []
    for n, line in enumerate(text.split("\n"), 1):
        # An allowed line may link the organisation or a site; it never
        # names K2 or K5.
        allowed = any(line.strip().startswith(a) for a in texts) or any(p.search(line) for p in pats)
        org, site, word = K2_ORG_LINK.search(line), K2_SITE.search(line), K2_WORD.search(line)
        if org and not allowed:
            name = "Alakazam-211" if org.group(0).lower().startswith("alakazam-") else "AlakazamLabs"
            out.append((n, f"links the {name} organisation", line))
        elif site and not allowed:
            out.append((n, f"links {site.group(0).lower()}", line))
        elif word:
            out.append((n, f"names {word.group(0).upper()}", line))
        elif internal_name(line):
            out.append((n, f"holds K2's internal {internal_name(line)!r}", line))
    return out


# The partner brand's command name ([cli] name), for the K2 commands our
# own text names in backticks; merge sets it for a partner's list.
PARTNER_CLI = None


def neutral(prose, product):
    """A partner's list names its own product, never K2 or K5, in our own text.
    Links stay as they are: one to K2's repository is refused, not hidden."""
    parts = re.split(r"(https?://\S+)", prose)
    for i in range(0, len(parts), 2):
        # K2's team is named by its own name, not the partner's product, and a
        # multiplayer kit by its maker and version, without its repository
        # (its link would name the organisation).
        p = re.sub(r"\bK2 Cores\b", "Cores", parts[i])
        p = re.sub(r"`Alakazam-211/k2-mpc-[\w.-]+`,\s*", "", p)
        if PARTNER_CLI:
            p = re.sub(r"`k2 ", f"`{PARTNER_CLI} ", p)
            for pat, to in INTERNAL:
                p = pat.sub(to, p)
        parts[i] = re.sub(r"\bK[25]\b", product, re.sub(r"\bK[25]'s\b", f"{product}'s", p))
    return "".join(parts)


# The programs by what they are, for a partner's list (it names none of them
# by K2's name). Every program cargo-deny.sh ships has one; a new one
# without is refused.
PROGRAM_ROLES = {
    "k2": "the desktop app",
    "k2-daemon": "the daemon",
    "k2-ptyd": "the terminal session host",
    "k2-export": "the document exporter",
    "k2-deckrender": "the slide renderer",
    "k2-scenerender": "the scene renderer",
    "k2-node": "the compute node",
    "k2-menubar": "the menu bar program",
    "k2-deskd": "the remote desktop helper",
    "k2-root-helper": "the root helper",
    "k2-app-engine": "the app engine",
    "k5-cli": "the command-line program",
    "k2-signer": "the signer",
    "k5-handover": "the handover program",
    "k2-embed": "the helper packer",
    "k5-guest-proto": "the wire between a compute node and its pool guests",
    "k5-agent": "the agent pane",
    "k5c": "the compute service's client",
    "k5-guest": "the program that runs a pool guest's job",
    "k5c-svc": "the compute service",
}


def program_role(name):
    """What a program is, for a partner's list."""
    if name in PROGRAM_ROLES:
        return PROGRAM_ROLES[name]
    if re.match(r"k[25](-|$)", name):
        die(f"{name} has no row in PROGRAM_ROLES: a partner's list names each of the project's programs by what it is")
    return name


# The comments the checks read in NOTICE.md and the supplement
# (check_notices.py reads them there, never in a generated list).
CHECKER_COMMENT = re.compile(r"^<!-- .* -->$")
CHECKER_WORDS = re.compile(r"\b(?:BEGIN|END) (?:FILE|NPM|COMMENTS)\b|\bIN THE GENERATED LIST\b")
IN_THE_LIST = re.compile(r"^<!-- IN THE GENERATED LIST: ([^>]+?) -->$", re.M)
# The supplement's paragraph about those comments, and what a partner's
# list says instead.
ABOUT_THE_COMMENTS = re.compile(r"^Each `BEGIN FILE` block is .*?\n(?=\n)", re.M | re.S)
NO_TEXT_UNDER_IT = ("Where a heading or a file name below has no text under it, its text is in\n"
                    "the sections above.\n")

# K2's own paths and names in our prose, for a partner's list.
INTERNAL = (
    (re.compile(r"~/\.k2/"), "<data folder>/"),
    (re.compile(r" \(`crates/k2-[a-z-]+`\)"), ""),
    (re.compile(r"(?<![\w/.-])crates/k2-(?=[a-z])"), ""),
    (re.compile(r"(?<![\w/.-])crates/k5-(?=agent)"), ""),
    (re.compile(r"(?<![\w/@.-])k5-(?=agent(?:-[a-z]+)*(?![\w-]))"), ""),
    (re.compile(r"(?<![\w/@.`-])k2-core(?![\w-])"), "the core library"),
    (re.compile(r"(?<![\w/@.-])k2-(?=(?:core|vault|" + "|".join(n[3:] for n in PROGRAM_ROLES if n.startswith("k2-")) + r")(?![\w-]))"), ""),
    (re.compile(r"(?<![\w-])k2:(?=[a-z])"), ""),
    (re.compile(r"`\.k[25]board`"), "board"),
)

# The real package names a partner's list keeps: the vendored multiplayer
# kits and their crates, the yrs fork's tag as the base kit's NOTICE.md
# names it, and our widget libraries.
PARTNER_NAMES = re.compile(
    r"k2[-_]mpc(?:[-_][a-z0-9_-]+)?(?:::\w+)?"
    r"|k2-yrs(?:-[0-9.]+-k2[0-9.]*)?"
    r"|k2-(?:activity|diff|help|markdown|png|thread)(?:@[0-9.]+)?")
K2_NAME = re.compile(r"(?<![A-Za-z0-9])(?:k[25][-_:][a-z][\w@:+.-]*|\.k[25]board\b)", re.I)


def internal_name(line):
    """The first of K2's internal names or the checks' comments a line of a
    partner's list holds, or None."""
    m = CHECKER_WORDS.search(line) or re.search(r"~/\.k[25]\b", line) or re.search(r"(?<![\w/.-])crates/k[25]-\S*", line)
    if m:
        return m.group(0)
    for m in K2_NAME.finditer(line):
        if not PARTNER_NAMES.fullmatch(m.group(0).rstrip(".:-_")):
            return m.group(0)
    return None


def partner_prose(prose, product):
    """Our own prose as a partner's list carries it: without the checks'
    comments (each alone on its line) and the empty lines they leave, and
    naming the partner's product."""
    kept = "\n".join(line for line in prose.split("\n") if not CHECKER_COMMENT.match(line))
    if kept != prose:
        # One empty line between two paragraphs, and one before a text.
        kept = re.sub(r"\n\n$", "\n", re.sub(r"\n{3,}", "\n\n", kept))
    return neutral(kept, product)


def named_texts_missing(root, sup, text):
    """The files a partner's supplement says the list carries above (its IN
    THE GENERATED LIST comments, read before they are stripped), and whose
    text it doesn't."""
    out = []
    for m in IN_THE_LIST.finditer(sup):
        for n in m.group(1).split():
            p = pathlib.Path(root) / n
            if n.startswith("npm:"):
                pkg, _sep, f = n[4:].rpartition("/")
                p = pathlib.Path(root) / "node_modules" / pkg.rsplit("@", 1)[0] / f
            if not p.is_file():
                out.append(f"{n}: not in the tree")
            elif clean(decode(p.read_bytes())).rstrip("\n") not in text:
                out.append(n)
    return out


APPENDICES = (("NOTICE.md", "7. NOTICE.md: the project's own notices, as they are"),
              ("scripts/notices/supplement.md", "8. The notices no package's own files supply, as they are"))


def read_appendix(root, rel):
    """NOTICE.md or the supplement, as it is: UTF-8, LF, no control
    character but tab, new line and form feed, ending in a new line."""
    p = pathlib.Path(root) / rel
    if not p.is_file():
        die(f"{rel} is missing: the list carries it as it is")
    raw = p.read_bytes()
    try:
        text = raw.decode("utf-8")
    except UnicodeDecodeError as e:
        die(f"{rel} is not UTF-8 ({e})")
    if "\r" in text or CONTROL.search(text.replace("\x0c", "")) or "\ufeff" in text:
        die(f"{rel} holds a CR, a byte-order mark or a control character: the list carries it as it is")
    if not text.endswith("\n"):
        die(f"{rel} does not end with a new line")
    return text


def appendix_lines(rel, text, once, partner=None):
    """An appendix as list elements: its prose as our own text, every
    fenced block (``` or ~~~~) verbatim. A block right after a BEGIN FILE,
    NPM or COMMENTS line goes in as it is (the check compares it with its
    source); any other block that repeats a text already printed names it
    instead."""
    out, prose, block, fence, pinned, heading = [], [], [], None, False, rel
    lines = text.rstrip("\n").split("\n")
    for i, line in enumerate(lines):
        if fence is None:
            if line.startswith("~~~~") or line.startswith("```"):
                fence = "~~~~" if line.startswith("~~~~") else "```"
                prev = next((lines[j] for j in range(i - 1, -1, -1) if lines[j].strip()), "")
                pinned = prev.startswith("<!-- BEGIN ")
                if prose:
                    out.append(partner_prose("\n".join(prose), partner) if partner else "\n".join(prose))
                    prose = []
                block = [line]
                continue
            if re.match(r"^#{1,6} ", line):
                heading = line.lstrip("#").strip()
                heading = neutral(heading, partner) if partner else heading
            prose.append(line)
            continue
        block.append(line)
        if line.strip() == fence:
            body = "\n".join(block[1:-1]) + "\n"
            where = f"{rel}, under \"{heading}\""
            if pinned:
                once.seen.setdefault(norm_text(body), where)
                out.append(Verbatim("\n".join(block)))
            else:
                got = once.emit(where, body)
                if len(got) == 2 and isinstance(got[0], Verbatim) and str(got[0]) == body.rstrip("\n"):
                    out.append(Verbatim("\n".join(block)))
                else:
                    out += got[:-1] if got and got[-1] == "" else got
            fence, block = None, []
    if fence is not None:
        die(f"{rel}: a fenced block ({fence}) is not closed")
    if prose:
        out.append(partner_prose("\n".join(prose), partner) if partner else "\n".join(prose))
    return out


# ── The licence files the crates ship ─────────────

# A file whose name starts with one of these words (any case), then
# nothing or a separator: LICENSE, LICENSE-MIT, COPYING.txt, NOTICE.md,
# COPYRIGHT, LICENCE.APACHE ...
LICENCE_NAME = re.compile(r"^(licen[cs]e|copying|notice|copyright)s?([-_. ].*)?$", re.IGNORECASE)
# ... unless it is code or data named after the word (src/license.rs).
CODE_SUFFIX = {
    ".rs", ".c", ".h", ".cc", ".cpp", ".cxx", ".hpp", ".hh", ".m", ".mm", ".py", ".js", ".mjs", ".ts", ".go",
    ".java", ".kt", ".swift", ".toml", ".json", ".yaml", ".yml", ".html", ".htm", ".css", ".sh", ".bash",
    ".ps1", ".pl", ".pm", ".rb", ".lua", ".in", ".cmake", ".s", ".asm", ".xml", ".svg", ".png", ".jpg",
    ".gif", ".ico", ".bin", ".gz", ".zip", ".hbs", ".tmpl", ".template", ".lock", ".wasm", ".o", ".a",
}
SKIP_DIRS = {".git", "target", "node_modules"}
# A licence or copyright file larger than this is data, not a notice.
MAX_LICENCE_FILE = 1 << 20

# The licences whose text needs no copyright line of its own: a crate on a
# standard text with one of these as a whole OR option is listed under it
# (so the list needs no copyright line it doesn't have).
NO_NOTICE = ("Apache-2.0", "Apache-2.0 WITH LLVM-exception", "Zlib", "0BSD", "MIT-0", "CC0-1.0")


def is_licence_file(path):
    name = path.name
    if not LICENCE_NAME.match(name):
        return False
    suffix = path.suffix.lower()
    if suffix in CODE_SUFFIX:
        return False
    return True


def licence_files_in(d, recursive=True):
    """(relative path, cleaned text) for every licence, copyright or NOTICE
    file under d (or just at its top), sorted by path."""
    found = []
    walker = os.walk(d) if recursive else [(str(d), [], [p.name for p in pathlib.Path(d).iterdir() if p.is_file()])]
    for top, dirs, files in walker:
        dirs[:] = sorted(x for x in dirs if x not in SKIP_DIRS and not x.startswith("."))
        for f in sorted(files):
            p = pathlib.Path(top) / f
            if not p.is_file() or p.is_symlink() or not is_licence_file(p):
                continue
            if p.stat().st_size > MAX_LICENCE_FILE:
                continue
            text = clean(decode(p.read_bytes()))
            if text.strip():
                found.append((os.path.relpath(p, d).replace(os.sep, "/"), text))
    return found


def shipped_files(crates, root):
    """Every licence, copyright and NOTICE file each crate's package ships,
    anywhere in it. A path crate (vendored in the tree) with none of its
    own takes the nearest folder above it, inside the tree, that has some
    (vendor/deckcraft's licence files for its crates)."""
    root = pathlib.Path(root).resolve()
    out = {}
    for key, c in sorted(crates.items()):
        d = crate_dir(c["pkg"])
        if not d.is_dir():
            die(f"{key[0]} {key[1]}: its source is not at {d} (run cargo fetch --locked first)")
        files = [(rel, text, None) for rel, text in licence_files_in(d)]
        if not files and key[2] == "path":
            up = d.resolve().parent
            while up != root and root in up.parents:
                top = licence_files_in(up, recursive=False)
                if top:
                    files = [(rel, text, os.path.relpath(up, root).replace(os.sep, "/")) for rel, text in top]
                    break
                up = up.parent
        if files:
            out[key] = files
    return out


# Files a partner's list leaves out, by exact path: the yrs fork's NOTICE is
# Alakazam Labs' own modification note (MIT carries no NOTICE duty) and names
# our branch. Its LICENSE still ships, and so does
# vendor/k2-mpc-base/NOTICE.md. Never a rule for all NOTICE files: some MIT
# crates keep their copyright lines in one.
PARTNER_LEAVE_OUT = ("vendor/k2-mpc-base/vendor/yrs/NOTICE",)


def partner_leave_out(shipped, crates, root):
    """(shipped, left out): `shipped` without the PARTNER_LEAVE_OUT files,
    and those files, as `<crate> <version>: <path>`."""
    root = pathlib.Path(root).resolve()
    kept, left = {}, []
    for key, files in shipped.items():
        keep = []
        for rel, text, src in files:
            full = (root / src / rel) if src else (crate_dir(crates[key]["pkg"]) / rel)
            path = os.path.relpath(full.resolve(), root).replace(os.sep, "/")
            if path in PARTNER_LEAVE_OUT:
                left.append(f"{key[0]} {key[1]}: {path}")
            else:
                keep.append((rel, text, src))
        if keep:
            kept[key] = keep
    return kept, left


# ── Clarifications: upstream licence files, checked in (rules 1 and 2) ──


def clarify_dir_name(key):
    return f"{key[0]}@{key[1]}"


def load_clarifications(cdir, wanted):
    """{key: {source, files:[(upstream path, text)]}} for each wanted crate
    that has a folder in cdir; the files are checked against the sha256s
    SOURCE.toml records."""
    out = {}
    cdir = pathlib.Path(cdir)
    for key in wanted:
        d = cdir / clarify_dir_name(key)
        if not (d / "SOURCE.toml").is_file():
            continue
        src = tomllib.loads((d / "SOURCE.toml").read_text())
        if src.get("crate") != key[0] or src.get("version") != key[1]:
            die(f"{d}/SOURCE.toml names {src.get('crate')} {src.get('version')}, not {key[0]} {key[1]}")
        files = []
        for f in src.get("file", []):
            p = d / f["stored"]
            if not p.is_file():
                die(f"{d}: {f['stored']} is missing")
            raw = p.read_bytes()
            if hashlib.sha256(raw).hexdigest() != f.get("sha256"):
                die(f"{d}: {f['stored']} does not match its sha256 in SOURCE.toml")
            files.append((f["upstream_path"], clean(decode(raw)), f.get("repository", src["repository"]), f.get("commit", src["commit"])))
        out[key] = {"source": src, "files": files}
    return out


def top_or(expr):
    """The operands of an expression's top-level OR, parentheses stripped."""
    parts, depth, cur = [], 0, ""
    tokens = re.split(r"(\(|\)|\s+)", expr.strip())
    for tok in tokens:
        if not tok or tok.isspace():
            cur += " " if cur else ""
            continue
        if tok == "(":
            depth += 1
        elif tok == ")":
            depth -= 1
        if depth == 0 and tok == "OR":
            parts.append(cur.strip())
            cur = ""
            continue
        cur += tok
    parts.append(cur.strip())

    def strip(p):
        p = re.sub(r"\s+", " ", p).replace("( ", "(").replace(" )", ")").strip()
        while p.startswith("(") and p.endswith(")"):
            p = p[1:-1].strip()
        return p

    return [strip(p) for p in parts if p.strip()]


def no_notice_option(expr):
    """The no-copyright-needed licence a crate can be listed under, if its
    expression offers one as a whole OR option (and isn't that licence
    alone)."""
    opts = top_or(expr)
    if len(opts) < 2:
        return None
    for want in NO_NOTICE:
        if want in opts:
            return want
    return None


# ── Which shipped files go in ────────────

# A licence file's family, from its name, else its first lines. Only a
# clear answer counts: a file that names two, or none, is kept.
NAME_FAMILY = [
    ("LGPL", re.compile(r"LGPL|LESSER")), ("AGPL", re.compile(r"AGPL|AFFERO")), ("GPL", re.compile(r"GPL")),
    ("MPL", re.compile(r"MPL|MOZILLA")), ("Apache", re.compile(r"APACHE|ASL")), ("MIT", re.compile(r"(?<![A-Z])MIT(?![A-Z])")),
    ("BSD", re.compile(r"BSD")), ("ISC", re.compile(r"(?<![A-Z])ISC(?![A-Z])")), ("Zlib", re.compile(r"ZLIB")),
    ("Unlicense", re.compile(r"UNLICEN[CS]E")), ("CC0", re.compile(r"CC0")), ("BSL", re.compile(r"BOOST|BSL")),
    ("Unicode", re.compile(r"UNICODE")), ("AFL", re.compile(r"(?<![A-Z])AFL(?![A-Z])")),
]
HEAD_FAMILY = [
    ("LGPL", re.compile(r"GNU (LESSER|LIBRARY) GENERAL PUBLIC LICENSE", re.I)),
    ("AGPL", re.compile(r"GNU AFFERO GENERAL PUBLIC LICENSE", re.I)),
    ("GPL", re.compile(r"GNU GENERAL PUBLIC LICENSE", re.I)),
    ("MPL", re.compile(r"Mozilla Public License", re.I)),
    ("Apache", re.compile(r"Apache License", re.I)),
    ("BSL", re.compile(r"Boost Software License", re.I)),
    ("Unlicense", re.compile(r"free and unencumbered software", re.I)),
    ("AFL", re.compile(r"Academic Free License", re.I)),
    ("MIT", re.compile(r"\bMIT License\b|Permission is hereby granted, free of charge", re.I)),
]
# Markers of a licence anywhere in a text (a combined file names several).
BODY_FAMILY = HEAD_FAMILY + [
    ("ISC", re.compile(r"Permission to use, copy, modify, and(/or)? distribute this software for any purpose", re.I)),
    ("BSD", re.compile(r"Redistribution and use in source and binary forms", re.I)),
    ("Zlib", re.compile(r"This software is provided 'as-is'", re.I)),
]


def body_families(text):
    found = {fam for fam, rx in BODY_FAMILY if rx.search(text)}
    if "LGPL" in found or "AGPL" in found:
        found.discard("GPL")
    return found


def file_family(rel, text):
    name = pathlib.PurePosixPath(rel).name.upper()
    hits = {fam for fam, rx in NAME_FAMILY if rx.search(name)}
    if "LGPL" in hits or "AGPL" in hits:
        hits.discard("GPL")
    if len(hits) == 1:
        return hits.pop()
    if hits:
        return None
    head = "\n".join(text.split("\n")[:15])
    found = {fam for fam, rx in HEAD_FAMILY if rx.search(head)}
    if "LGPL" in found or "AGPL" in found:
        found.discard("GPL")
    return found.pop() if len(found) == 1 else None


def id_family(lid):
    lid = lid.split(" WITH ")[0]
    for prefix, fam in (("LGPL", "LGPL"), ("AGPL", "AGPL"), ("GPL", "GPL"), ("MPL", "MPL"), ("Apache", "Apache"),
                        ("MIT-0", "MIT-0"), ("MIT", "MIT"), ("0BSD", "0BSD"), ("BSD", "BSD"), ("ISC", "ISC"),
                        ("Zlib", "Zlib"), ("Unlicense", "Unlicense"), ("CC0", "CC0"), ("BSL", "BSL"),
                        ("Unicode", "Unicode"), ("AFL", "AFL")):
        if lid.startswith(prefix):
            return fam
    return lid


def load_bundled(path):
    """scripts/notices/bundled.toml: a -sys crate's bundled parts."""
    doc = tomllib.loads(pathlib.Path(path).read_text()) if pathlib.Path(path).is_file() else {}
    parts = doc.get("part", [])
    for p in parts:
        p.setdefault("paths", [])
        if "crate_prefix" in p:
            p.setdefault("crate", p["crate_prefix"] + "*")
        for k in ("crate", "part", "status"):
            if k not in p:
                die(f"{path}: a [[part]] without {k}: {p!r}")
        if p.get("builds", "all") not in ("all", "public"):
            die(f"{path}: {p['crate']} {p['part']}: builds is all or public, not {p['builds']!r}")
        for ex in p.get("excerpts", []):
            for k in ("file", "start", "end", "title", "sha256"):
                if not ex.get(k):
                    die(f"{path}: {p['crate']} {p['part']}: an excerpt without {k} (every excerpt records the sha256 "
                        f"of its text, so a change upstream stops the build): {ex!r}")
        if p["status"] not in ("compiled", "not-compiled", "pending", "own", "build-only", "import-library"):
            die(f"{path}: {p['crate']} {p['part']}: status is compiled, not-compiled, pending, own, build-only or import-library, not {p['status']!r}")
    return parts


def excerpt_body(lines):
    """An excerpt's lines with the comment marks C and SQLite put before
    each line taken off (/*, */, *, **)."""
    return "\n".join(re.sub(r"^\s*(/\*+|\*+/|\*+)\s?", "", l) for l in lines)


def row_matches(row, name):
    """A row names one crate, or (crate_prefix) every crate whose name
    starts so: windows-rs's import-library crates, whatever their version."""
    if "crate_prefix" in row:
        return name.startswith(row["crate_prefix"])
    return row["crate"] == name


def brand_id(root):
    """The brand this build is for: K2_BRAND_DIR's brand.toml (as
    crates/k2-brand reads it), else brand/k2."""
    d = os.environ.get("K2_BRAND_DIR") or "brand/k2"
    f = pathlib.Path(root) / d / "brand.toml"
    if not f.is_file():
        die(f"no brand file at {f} (K2_BRAND_DIR)")
    return tomllib.loads(f.read_text()).get("id", "")


def brand_names(root):
    """(id, product name) of the brand this build is for."""
    d = os.environ.get("K2_BRAND_DIR") or "brand/k2"
    f = pathlib.Path(root) / d / "brand.toml"
    if not f.is_file():
        die(f"no brand file at {f} (K2_BRAND_DIR)")
    doc = tomllib.loads(f.read_text())
    return doc.get("id", ""), (doc.get("names") or {}).get("product") or doc.get("id", "")


def brand_cli(root):
    """The command name of the brand this build is for ([cli] name)."""
    d = os.environ.get("K2_BRAND_DIR") or "brand/k2"
    doc = tomllib.loads((pathlib.Path(root) / d / "brand.toml").read_text())
    return (doc.get("cli") or {}).get("name") or doc.get("id", "")


# Hosts every brand may share (a code host): never read as K2's own.
SHARED_HOSTS = ("github.com", "raw.githubusercontent.com", "objects.githubusercontent.com")


def own_hosts(root):
    """The hosts the project's own brands answer on: each own
    brand's [zones] label and the hosts of its [control], [package] and
    [feeds] fields, but the shared code hosts."""
    hosts = set()
    for b in OWN_BRANDS:
        f = pathlib.Path(root) / "brand" / b / "brand.toml"
        if not f.is_file():
            continue
        doc = tomllib.loads(f.read_text())
        vals = [(doc.get("zones") or {}).get("label", "")]
        for table in ("control", "package", "feeds"):
            vals += [v for v in (doc.get(table) or {}).values() if isinstance(v, str)]
        for v in vals:
            h = re.sub(r"^[a-z]+://", "", v.strip().lower()).split("/")[0].split(":")[0]
            if "." in h and h not in SHARED_HOSTS:
                hosts.add(h)
    return sorted(hosts)


def own_contact(root, contact):
    """Why a partner's --source-contact is the project's own, or None: it
    names an own brand's host (or a name under it) or links the Alakazam-211
    organisation, in any case."""
    low = contact.lower()
    for h in own_hosts(root):
        if re.search(r"(?<![\w-])(?:[\w-]+\.)*" + re.escape(h) + r"(?![\w-])", low):
            return f"it names {h}, one of the project's own hosts"
    if K2_ORG_LINK.search(contact):
        return "it links the Alakazam-211 organisation"
    return None


def partner_refusals(crates, bundled, release_targets, brand):
    """A part marked `builds = "public"` may be compiled only into the
    public (k2) brand's builds: a partner build that has the crate fails."""
    if brand in OWN_BRANDS:
        return []
    out = []
    for row in bundled:
        if row.get("builds") != "public" or row["status"] != "compiled":
            continue
        if not set(release_targets) & set(row.get("targets", [])):
            continue
        for key in crates:
            if row_matches(row, key[0]):
                out.append(f"{key[0]} {key[1]}: its {row['part']} is for public builds only ({row.get('builds_note', 'bundled.toml')}), "
                           f"and this is a {brand} build")
    return out


def select_files(crates, files, taken, bundled, release_targets, own=(), allowed=(), partial=False, rows_out=None):
    """The shipped files that go in, and what was left out and why.

    An option not taken: when the crate's expression
    offers a choice (OR) and a file clearly belongs only to an option no
    licence the crate is listed under shares, it is left out when that
    licence is copyleft or off the allowlist (self_cell's LICENSE-GPLv2
    when Apache-2.0 is taken). A permissive file stays, even for an option
    not taken. A combined file that also carries a taken licence stays, and
    so does a crate's only licence material.

    Bundled code: a -sys crate's bundled code (a file below the top of its
    package) goes in only for a part bundled.toml marks as compiled on a
    release target. A part marked pending, or not compiled, is left out
    and reported; a file no part covers fails the gate."""
    kept, extras, dropped, sys_parts, errs = {}, {}, [], [], []
    release = set(release_targets)
    for key, fl in sorted(files.items()):
        c = crates[key]
        expr = c["expr"]
        expr_fams = {id_family(i) for i in lic_ids(expr) if i != "WITH"}
        took = {id_family(i) for i in taken.get(key, set())}
        choice = " OR " in f" {expr} "
        out, maybe = [], []
        for rel, text, base in fl:
            if key[0].endswith("-sys") and base is None and "/" in rel:
                # The part whose path is the longest prefix of the file's.
                rows = sorted(((len(x), p) for p in bundled if row_matches(p, key[0]) for x in p["paths"]
                               if rel.startswith(x.rstrip("/") + "/")), key=lambda r: -r[0])
                if not rows:
                    errs.append(f"{key[0]} {key[1]}: {rel} is bundled code no part of scripts/notices/bundled.toml covers: add the part")
                    continue
                row = rows[0][1]
                on = sorted(release & set(row.get("targets", [])))
                if row["status"] == "compiled" and on and ("include" not in row or rel in row["include"]):
                    out.append((rel, text, base))
                    sys_parts.append(f"{key[0]} {key[1]}: {rel} in (part {row['part']}, compiled on {', '.join(on)})")
                else:
                    if row["status"] == "pending":
                        why = "pending a licence ruling"
                    elif row["status"] == "compiled" and on:
                        why = "compiled, but not one of the part's texts"
                    else:
                        why = "not compiled on a release target"
                    sys_parts.append(f"{key[0]} {key[1]}: {rel} left out (part {row['part']}: {why})")
                continue
            fam = file_family(rel, text)
            if (choice and fam and fam in expr_fams and fam not in took and fam not in allowed
                    and not (body_families(text) & took)):
                maybe.append((rel, text, base, fam))
                continue
            out.append((rel, text, base))
        if maybe and not out and key not in own:
            # Leaving these out would leave the crate with no notice of its own.
            out = [(rel, text, base) for rel, text, base, _f in maybe]
            maybe = []
        for rel, _t, _b, fam in maybe:
            dropped.append(f"{key[0]} {key[1]} ({expr}): {rel} left out ({fam}; listed under "
                           f"{', '.join(sorted(taken.get(key, set()))) or '?'})")
        if out:
            kept[key] = out
    # A compiled part's excerpts and lines, for every crate (pg_query's
    # Bison exception, libgit2's Rich Salz line, SQLite's).
    for key, c in sorted(crates.items()):
        d = crate_dir(c["pkg"])
        for row in bundled:
            if not row_matches(row, key[0]) or row["status"] != "compiled":
                continue
            on = sorted(release & set(row.get("targets", [])))
            if not on:
                continue
            for ex in row.get("excerpts", []):
                f = d / ex["file"]
                if not f.is_file():
                    errs.append(f"{key[0]} {key[1]}: bundled.toml's excerpt file {ex['file']} is not in the package")
                    continue
                lines = decode(f.read_bytes()).split("\n")
                try:
                    a = next(i for i, l in enumerate(lines) if ex["start"] in l)
                    b = next(i for i in range(a, len(lines)) if ex["end"] in lines[i])
                except StopIteration:
                    errs.append(f"{key[0]} {key[1]}: {ex['file']} has no text from {ex['start']!r} to {ex['end']!r}")
                    continue
                body = clean(excerpt_body(lines[a:b + 1]))
                got = hashlib.sha256(body.encode()).hexdigest()
                if got != ex["sha256"]:
                    errs.append(f"{key[0]} {key[1]}: the text of bundled.toml's excerpt from {ex['file']} ({ex['title']}) "
                                f"changed upstream (sha256 {got}, bundled.toml records {ex['sha256']}): read it again, "
                                "then record its new sha256 there")
                    continue
                extras.setdefault(key, []).append((f"{ex['file']} ({ex['title']})", body, None))
                sys_parts.append(f"{key[0]} {key[1]}: {ex['title']} in (part {row['part']}, compiled on {', '.join(on)})")
            text_lines = list(row.get("lines", []))
            if text_lines:
                version = ""
                vf = row.get("version_from")
                if vf:
                    f = d / vf["file"]
                    m = re.search(vf["regex"], decode(f.read_bytes())) if f.is_file() else None
                    if not m:
                        errs.append(f"{key[0]} {key[1]}: bundled.toml's version_from finds no version in {vf['file']}")
                        continue
                    version = m.group(1)
                body = "\n".join(l.replace("{version}", version) for l in text_lines) + "\n"
                extras.setdefault(key, []).append((f"{row['part']} (a notice line)", body, None))
                sys_parts.append(f"{key[0]} {key[1]}: {row['part']}: {body.strip()} (compiled on {', '.join(on)})")
    for row in bundled:
        if not any(row_matches(row, k[0]) for k in crates):
            if partial:
                # A list for part of the programs (-p): the row is another
                # program's, left out here and named in the report.
                if rows_out is not None:
                    rows_out.append(f"{row['crate']}: {row['part']}")
                continue
            errs.append(f"scripts/notices/bundled.toml names {row['crate']}, which no shipped program has: remove its rows")
    errs = sorted(set(errs), key=errs.index)
    return kept, extras, dropped, sys_parts, errs


# ── The bundled-code gate ────────────────────────────────────────────────

NATIVE_SRC = {".c", ".cc", ".cpp", ".cxx", ".m", ".mm", ".s", ".asm"}
STATIC_LIB = {".a", ".lib"}
NATIVE_TOOLS = {"cc", "cmake", "nasm_rs", "cxx_build"}
NOT_SHIPPED_DIRS = {"test", "tests", "test-data", "testdata", "test_data", "examples", "example", "benches", "docs", "doc", ".git"}


def bundled_code(crates, metadata, bundled):
    """Each crate in the list that compiles bundled C, C++, Objective-C or
    asm (a native source file in its package and cc, cmake or nasm among
    its build dependencies as resolved), or links a prebuilt static
    library in its package: [(key, what, rows signed off)]."""
    pkgs = {(p["name"], p["version"]): p for p in metadata.get("packages", [])}
    nodes = {n["id"]: n for n in (metadata.get("resolve") or {}).get("nodes", [])}
    out = []
    for key, c in sorted(crates.items()):
        p = pkgs.get((key[0], key[1]))
        if not p:
            continue
        node = nodes.get(p["id"], {})
        tools = {d["name"] for d in node.get("deps", []) if any(k.get("kind") == "build" for k in d.get("dep_kinds", []))}
        nat = st = 0
        for top, dirs, fs in os.walk(crate_dir(c["pkg"])):
            dirs[:] = [x for x in dirs if x.lower() not in NOT_SHIPPED_DIRS]
            for f in fs:
                ext = pathlib.PurePosixPath(f).suffix.lower()
                nat += ext in NATIVE_SRC
                st += ext in STATIC_LIB
        what = []
        if nat and tools & NATIVE_TOOLS:
            what.append(f"compiles {nat} native source file(s) ({', '.join(sorted(tools & NATIVE_TOOLS))})")
        if st:
            what.append(f"carries {st} prebuilt static librar{'y' if st == 1 else 'ies'}")
        if what:
            rows = [r for r in bundled if row_matches(r, key[0]) and str(r.get("signed_off", "")).strip()]
            out.append((key, "; ".join(what), rows))
    return out


# Folders of code vendored from others (another team's crates, as they
# publish them): a crate there marked publish = false is still third-party
# code, though cargo-about skips it as private.
VENDORED_DIRS = ("vendor/", "third_party/")


def reached(metadata, roots):
    """The package ids the programs (roots, by package name) reach through
    normal or build dependencies, the roots included."""
    pkgs = {p["id"]: p for p in metadata.get("packages", [])}
    nodes = {n["id"]: n for n in (metadata.get("resolve") or {}).get("nodes", [])}
    todo = [i for i, p in pkgs.items() if p["name"] in roots and p.get("source") is None]
    seen = set(todo)
    while todo:
        for d in nodes.get(todo.pop(), {}).get("deps", []):
            kinds = {k.get("kind") for k in d.get("dep_kinds", [])} or {None}
            if kinds & {None, "build"} and d["pkg"] not in seen:
                seen.add(d["pkg"])
                todo.append(d["pkg"])
    return seen


def graph_dirs(metadata, root, roots):
    """The tree's folders (relative) of the path packages the programs reach."""
    root = pathlib.Path(root).resolve()
    pkgs = {p["id"]: p for p in metadata.get("packages", [])}
    out = set()
    for i in reached(metadata, roots):
        p = pkgs.get(i)
        if p and p.get("source") is None and p.get("manifest_path"):
            try:
                out.add(pathlib.Path(p["manifest_path"]).resolve().parent.relative_to(root).as_posix())
            except ValueError:
                pass
    return out


def vendored_private(metadata, root, roots):
    """The packages under VENDORED_DIRS marked publish = false that the
    shipped programs (roots, by package name) reach through normal or
    build dependencies (their licence and NOTICE files go in even
    though cargo-about skips them as private)."""
    root = pathlib.Path(root).resolve()
    pkgs = {p["id"]: p for p in metadata.get("packages", [])}
    seen = reached(metadata, roots)
    out = []
    for i in sorted(seen):
        p = pkgs.get(i)
        if not p or p.get("source") is not None or p.get("publish") != []:
            continue
        try:
            rel = pathlib.Path(p["manifest_path"]).resolve().relative_to(root).as_posix()
        except ValueError:
            continue
        if rel.startswith(VENDORED_DIRS):
            out.append(p)
    return out


def classify(crates, own, files, clar):
    """How each crate's own notice is covered: own (a file it ships),
    vendor (the tree's folder above it), upstream (a checked-in upstream
    file), option (listed under a licence that needs no copyright line),
    authors (upstream has no file either: the Cargo authors), or missing."""
    out = {}
    for key, c in crates.items():
        if key in own or (key in files and all(f[2] is None for f in files[key])):
            out[key] = ("own", None)
        elif key in files:
            out[key] = ("vendor", files[key][0][2])
        elif key in clar and clar[key]["files"]:
            out[key] = ("upstream", None)
        elif no_notice_option(c["expr"]):
            out[key] = ("option", no_notice_option(c["expr"]))
        elif key in clar:
            out[key] = ("authors", None)
        else:
            out[key] = ("missing", None)
    return out


# Licences whose crates need an exact-version Source Code Form line (the
# MPL-2.0 exceptions): section 5 names each one's crates.io page, upstream
# repository and published commit, and that it is used unmodified. The gate
# (mpl_source_gate) holds the list to it.
SOURCE_FORM_LICENCES = ("MPL-2.0",)
REGISTRY_SOURCES = ("registry+https://github.com/rust-lang/crates.io-index", "sparse+https://index.crates.io")


def crates_io_line(name, version):
    return f"https://crates.io/crates/{name}/{version}"


def source_form_lines(key, c):
    """Section 5's lines for a crate under a licence that needs its Source
    Code Form named: exact version, crates.io page, upstream repository
    and commit, unmodified."""
    pkg = c["pkg"]
    out = [f"  {key[0]} {key[1]}  {c['expr']}",
           f"    Source Code Form: {crates_io_line(key[0], key[1])}"]
    repo = (pkg.get("repository") or "").strip()
    sha = vcs_info(pkg).get("sha1")
    if repo:
        out.append(f"    Upstream repository: {repo}" + (f" (published from commit {sha})" if sha else ""))
    out.append(f"    {key[0]} {key[1]} is used unmodified.")
    return out


# ── The MPL-2.0 source lines and the release tag ─

TAG_PLACEHOLDER = "v<version>"


def release_repo_names():
    """The release repo's names (its old name and, after the move, its new
    one): a link to K2's source may name any of them, so the move's link
    update is not a red check on either side of it.
    scripts/check-third-party-notices.sh exports release-repo.sh's
    K2_RELEASE_REPO_NAMES; run without it, this reads that file from this
    script's own tree (never K2_NOTICES_ROOT's: tests point that at a
    copy). Empty fails loudly."""
    names = os.environ.get("K2_RELEASE_REPO_NAMES")
    if names is None:
        lib = pathlib.Path(__file__).resolve().parent.parent / "lib" / "release-repo.sh"
        m = re.search(r'^K2_RELEASE_REPO_NAMES="([^"]*)"$', lib.read_text(), re.M) if lib.is_file() else None
        names = m.group(1) if m else ""
    if not names.split():
        sys.exit("  FAIL: K2_RELEASE_REPO_NAMES is empty (scripts/lib/release-repo.sh)")
    return names.split()


RELEASE_REPOS = release_repo_names()
RELEASE_REPOS_RE = "(?:" + "|".join(re.escape(r) for r in RELEASE_REPOS) + ")"
# A link to K2's source at a release tag, under any of the repo's names: the
# version, or the placeholder.
K2_TAG_LINK = re.compile(r"https://github\.com/" + RELEASE_REPOS_RE
                         + r"/(?:blob|tree)/(v(?:<version>|[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.]+)?))/")
MPL_FILES = "scripts/brand/mpl-files.tsv"


def tree_version(root):
    return json.loads((pathlib.Path(root) / "package.json").read_text())["version"]


def mpl_source_gate(root, deny, crates, text, renderer, scope=None):
    """The findings (empty: it passes) for the final list:

    - rule 5: every crate deny.toml lets in under a licence that needs its
      Source Code Form named, at each version in this graph, has its
      crates.io line, and only a crates.io crate can be let in so; and every
      strict MPL-2.0 row of scripts/brand/mpl-files.tsv (when the tree has
      it) that this graph ships has its exact-version line: a cargo row
      whose crate and version are in the graph, an npm row when the
      renderer's builds are in the list, and a file in the tree always (a
      link to it in K2's source at this release's tag). Rows under
      "MPL-2.0 OR" another licence are taken under the other one;
    - rule 3: no release-tag placeholder, and every link to K2's source at
      a tag names package.json's version.

    Also returns the rows skipped as not in this graph, for the report."""
    root = pathlib.Path(root)
    errs, skipped = [], []
    links = list(K2_TAG_LINK.finditer(text))
    tsv = root / MPL_FILES
    version = tree_version(root) if links or tsv.is_file() else None
    if not tsv.is_file():
        # The MPL source gate would check nothing.
        errs.append(f"{MPL_FILES} is missing: rule 5 checks the MPL-2.0 files it lists (restore it, or move the rule with it)")
    need_form = {}
    for e in deny.get("licenses", {}).get("exceptions", []):
        for lid in e["allow"]:
            if lid in SOURCE_FORM_LICENCES:
                need_form[e["crate"]] = lid
    in_graph = {(k[0], k[1]) for k in crates}
    for key, c in sorted(crates.items()):
        lid = need_form.get(key[0])
        if not lid:
            continue
        if not str(c["pkg"].get("source") or "").startswith(REGISTRY_SOURCES):
            errs.append(f"{key[0]} {key[1]} ({lid}, deny.toml exception): not a crates.io crate, so it has no "
                        "exact-version Source Code Form line; take it from crates.io, or get a licence ruling")
        elif crates_io_line(key[0], key[1]) not in text:
            errs.append(f"{key[0]} {key[1]} ({lid}, deny.toml exception): no source line {crates_io_line(key[0], key[1])}")
    if tsv.is_file():
        k2 = [f"https://github.com/{r}/{kind}/v{version}/" for r in RELEASE_REPOS for kind in ("blob", "tree")]
        rows = 0
        for i, raw in enumerate(tsv.read_text().splitlines(), 1):
            if not raw.strip() or raw.lstrip().startswith("#"):
                continue
            f = raw.split("\t")
            if len(f) < 3:
                errs.append(f"{MPL_FILES} line {i}: want three tab-separated fields")
                continue
            item, lic = f[0].strip(), f[1].strip()
            if lic != "MPL-2.0":
                continue
            rows += 1
            what = f"{item} ({MPL_FILES} line {i})"
            if item.startswith("cargo:"):
                m = re.fullmatch(r"cargo:([^@]+)@(.+)", item)
                if not m:
                    errs.append(f"{what}: want cargo:<crate>@<version>")
                elif (m.group(1), m.group(2)) not in in_graph:
                    skipped.append(f"{what}: not in this graph")
                elif crates_io_line(m.group(1), m.group(2)) not in text:
                    errs.append(f"{what}: no source line {crates_io_line(m.group(1), m.group(2))}")
            elif item.startswith("npm:"):
                m = re.fullmatch(r"npm:((?:@[^/@]+/)?[^/@]+)@([^/]+)/.+", item)
                if not m:
                    errs.append(f"{what}: want npm:<package>@<version>/<path or glob>")
                elif not renderer:
                    skipped.append(f"{what}: the renderer is not in this list")
                elif f"https://www.npmjs.com/package/{m.group(1)}/v/{m.group(2)}" not in text:
                    errs.append(f"{what}: no source line https://www.npmjs.com/package/{m.group(1)}/v/{m.group(2)}")
            else:
                hits = sorted(str(h.relative_to(root)) for h in root.glob(item) if h.is_file())
                if not hits:
                    errs.append(f"{what}: names no file in the tree")
                for h in hits:
                    if scope is not None and not scope.ships_path(h):
                        skipped.append(f"{what}: {h} is not in this list's programs")
                    elif scope is not None and scope.partner and h.endswith("/public_suffix_list.dat"):
                        com = re.search(r"^// COMMIT: ([0-9a-f]{40})", (root / h).read_text(), re.M)
                        if not com or psl_upstream_link(com.group(1)) not in text:
                            errs.append(f"{what}: no source line at the list's upstream commit "
                                        f"({psl_upstream_link(com.group(1) if com else '<commit>')})")
                    elif not any(l + h in text for l in k2):
                        errs.append(f"{what}: no source line {k2[1]}{h}")
        if rows == 0:
            errs.append(f"{MPL_FILES} has no MPL-2.0 row")
    if TAG_PLACEHOLDER in text:
        n = text.count("\n", 0, text.index(TAG_PLACEHOLDER)) + 1
        errs.append(f"line {n} holds the placeholder {TAG_PLACEHOLDER}: a shipped notice names a real release "
                    "(release.sh Step 1 writes it: scripts/check-third-party-notices.sh --set-tag <version>)")
    for m in links:
        if m.group(1) not in (TAG_PLACEHOLDER, f"v{version}"):
            n = text.count("\n", 0, m.start()) + 1
            errs.append(f"line {n} links K2's source at {m.group(1)}, but package.json is {version}")
    return errs, skipped


def vcs_info(pkg):
    p = crate_dir(pkg) / ".cargo_vcs_info.json"
    if not p.is_file():
        return {}
    try:
        doc = json.loads(p.read_text())
    except json.JSONDecodeError:
        return {}
    return {"sha1": (doc.get("git") or {}).get("sha1"), "path_in_vcs": doc.get("path_in_vcs", "")}


def lock_sha(root):
    return hashlib.sha256((pathlib.Path(root) / "Cargo.lock").read_bytes()).hexdigest()


def render(root, about_version, runs, deny, crates, texts, files, clar, kinds, appendices, npm_part=None, npm_server=False,
           partner=None):
    targets = deny.get("graph", {}).get("targets", [])
    programs = [program_role(name) if partner else name for name, _ in runs]
    text_set = {t["text"] for t in texts.values()}
    # Section 3: every shipped or upstream file whose text section 2 does
    # not already carry, each distinct text once, with who ships it.
    extra = {}
    for key, fl in files.items():
        for rel, text, base in fl:
            if text in text_set:
                continue
            where = f"{base}/{rel}" if base else rel
            extra.setdefault(text, []).append(f"{key[0]} {key[1]}: {where}" + (" (in the source tree)" if base else ""))
    upstream = []
    for key, cl in sorted(clar.items()):
        src = cl["source"]
        for up, text, repo, commit in cl["files"]:
            upstream.append((key, repo, commit, up, text))
    authors = sorted(k for k, v in kinds.items() if v[0] == "authors")
    options = sorted(k for k, v in kinds.items() if v[0] == "option")

    out = [HEAD, ""]
    out += wrap(
        "The third-party Rust crates built into these programs: "
        + ", ".join(programs)
        + ". Each crate is listed once, with its licence and where its source is; then the full text of every "
        "licence they use; then every licence, copyright and NOTICE file the crates ship, verbatim; then the "
        "upstream licence files of the crates that ship none; then the licences accepted by a recorded "
        "exception; then (section 6) "
        + ("the JavaScript the daemon carries (the Zen widget library)" if npm_server
           else "the JavaScript the app's web interface bundles" if npm_part is not None
           else "none: these programs carry no JavaScript")
        + "; then the project's NOTICE.md (section 7) and the notices no package's own files supply (section 8), "
        "as they are. Each text is printed once: a later copy names the first."
    )
    out += [""]
    out += wrap(
        f"Generated by cargo-about {about_version} from Cargo.lock (sha256 {lock_sha(root)}), for the targets "
        f"{', '.join(targets)}, with each program's default features. Dev-dependencies are left out; build-time "
        "dependencies are kept."
    )
    out += ["", f"{len(crates)} crates, {len(texts)} licence texts, {len(extra)} more files the crates ship, "
                f"{len(upstream)} upstream files.", ""]

    out += [RULE, "1. The crates", RULE, ""]
    for key, c in sorted(crates.items()):
        pkg = c["pkg"]
        out.append(f"{pkg['name']} {pkg['version']}  {c['expr']}  {link(pkg)}")
        kind, arg = kinds[key]
        if kind == "option":
            out.append(f"    listed under {arg}: the package ships no licence file of its own")
        elif kind == "authors":
            authors_of = ", ".join(pkg.get("authors") or []) or "not named in its manifest"
            out.append(f"    Copyright (c) the {pkg['name']} authors ({authors_of}): neither the package nor its "
                       "upstream repository has a licence file")
        elif kind == "upstream":
            src = clar[key]["source"]
            out.append(f"    licence files from {src['repository']} at {src['commit']} (section 4)")
        elif kind == "vendor":
            out.append(f"    licence files from {arg}/ in the source tree (section 3)")
    out.append("")

    once = Once()
    out += [RULE, "2. The licence texts", RULE, ""]
    for t in sorted(texts.values(), key=lambda t: (t["id"], sorted(k[:2] for k in t["used"]), t["text"])):
        users = sorted(f"{k[0]} {k[1]}" for k in t["used"])
        out.append(THIN)
        out.append(f"{t['name']} ({t['id']})")
        if t["from"]:
            out.append(f"Text from {t['from'][0][0]} {t['from'][0][1]}: {t['from'][1]}")
        else:
            out.append("The licence's standard text.")
        out += wrap("Used by: " + ", ".join(users))
        out += [""] + once.emit(f"section 2, {t['name']} ({t['id']})", t["text"])

    out += [RULE, "3. Licence, copyright and NOTICE files the crates ship", RULE, ""]
    if not extra:
        out += ["Every file the crates ship is in section 2.", ""]
    for text in sorted(extra, key=lambda t: (sorted(extra[t]), t)):
        out.append(THIN)
        out += wrap("From " + "; ".join(sorted(extra[text])))
        out += [""] + once.emit(f"section 3, from {sorted(extra[text])[0]}", text)

    out += [RULE, "4. Upstream licence files of crates that ship none", RULE, ""]
    for key, repo, commit, up, text in upstream:
        out.append(THIN)
        out.append(f"{key[0]} {key[1]}: {up}, from {repo} at {commit}")
        out += [""] + once.emit(f"section 4, {key[0]} {key[1]}: {up}", text)
    for key, cl in sorted(clar.items()):
        note = cl["source"].get("note")
        if note:
            out.append(THIN)
            out += wrap(f"{key[0]} {key[1]}: {note}")
            out.append("")
    if not upstream:
        out += ["None.", ""]

    out += [RULE, "5. Recorded exceptions", RULE, ""]
    by_licence = {}
    for e in deny.get("licenses", {}).get("exceptions", []):
        for lid in e["allow"]:
            by_licence.setdefault(lid, []).append(e["crate"])
    for lid in sorted(by_licence):
        names = set(by_licence[lid])
        present = sorted((k, c) for k, c in crates.items() if k[0] in names)
        out.append(THIN)
        out.append(f"Crates under {lid}, accepted by a recorded exception (deny.toml), unmodified:")
        if lid in SOURCE_FORM_LICENCES and present:
            out += [""] + wrap(
                f"Each is the crate as published on crates.io, at the version named; Cargo.lock pins it by its "
                f"crates.io checksum. Its Source Code Form ({lid} section 3.2) is that published source, at the "
                "crates.io page below; its upstream repository is named beside it, with the commit it was "
                "published from where the package records one.")
        out.append("")
        if not present:
            out.append("  none in these programs")
        for k, c in present:
            if lid in SOURCE_FORM_LICENCES:
                out += source_form_lines(k, c)
            else:
                out.append(f"  {k[0]} {k[1]}  {c['expr']}  source: {link(c['pkg'])}")
        out.append("")
    if npm_part is not None:
        import npm_notices
        known = {t["text"] for t in texts.values()} | {t for fl in files.values() for _r, t, _b in fl}
        standard = {t["id"]: t["text"] for t in sorted(texts.values(), key=lambda t: (t["id"], t["text"])) if not t["from"]}
        out += npm_notices.render(*npm_part, known, standard, server=npm_server, once=once,
                                  daemon=program_role("k2-daemon") if partner else "k2-daemon")
    for (rel, title), text in zip(APPENDICES, appendices):
        out += [RULE, title, RULE, ""]
        out += appendix_lines(rel, text, once, partner)
        out += [""]
    out += [END]
    text = "\n".join(out) + "\n"
    # The final text, everything in it: no placeholder marker, and the end
    # line only once, as the last line.
    if MARKER in text:
        die("the generated list holds the placeholder marker")
    if "\ufffd" in text:
        bad = [line for line in text.split("\n") if "\ufffd" in line][:3]
        die(f"the list has a U+FFFD replacement character (a text was decoded wrongly): {bad!r}")
    if text.split("\n").count(END) != 1:
        die(f"a text in the list has a line that is only {END!r}")
    # The MPL-2.0 text alone, once; each combined licence file once.
    units = [str(el) for el in out if isinstance(el, Verbatim)]
    alone = [u for u in units if standalone_mpl(u)]
    if len(alone) > 1:
        die(f"the list prints the MPL-2.0 text alone {len(alone)} times; it prints it once (a later copy names the first)")
    combined = [norm_text(u) for u in units if combined_mpl(u)]
    if len(combined) != len(set(combined)):
        die("the list prints a combined licence file (MPL-2.0 with another licence) more than once")
    return text, {"authors": authors, "options": options, "extra": len(extra), "upstream": len(upstream),
                  "verbatim": verbatim_spans(out), "mpl_alone": len(alone), "mpl_combined": len(combined)}


def wrap(s, width=76):
    words, lines, cur = s.split(" "), [], ""
    for w in words:
        if cur and len(cur) + 1 + len(w) > width:
            lines.append(cur)
            cur = w
        else:
            cur = f"{cur} {w}" if cur else w
    if cur:
        lines.append(cur)
    return lines


def cmd_merge(args):
    opts = {"--root": None, "--about-version": None, "--out": None, "--report": None, "--plan": None, "--clarify": None,
            "--metadata": None, "--source-contact": None, "--app-program": None, "--partial": None}
    pairs, npm_runs = [], []
    it = iter(args)
    for a in it:
        if a == "--npm":
            v = next(it, None) or die("--npm needs <build>=<modules.json>")
            b, sep, f = v.partition("=")
            if not sep:
                die(f"--npm is <build>=<modules.json>, not {v!r}")
            npm_runs.append((b, f))
        elif a in opts:
            opts[a] = next(it, None) or die(f"{a} needs a value")
        else:
            pairs.append(a)
    for k in ("--root", "--about-version", "--out"):
        if not opts[k]:
            die(f"merge needs {k}")
    root = pathlib.Path(opts["--root"])
    cdir = pathlib.Path(opts["--clarify"] or (root / "scripts/notices/clarify"))
    deny = tomllib.loads((root / "deny.toml").read_text())
    runs = load_runs(pairs)
    # Who the list is for: a partner's build names its own product and
    # contact, never K2's; its contact is an input.
    brand, product = brand_names(root)
    global PARTNER_CLI
    PARTNER_CLI = None if brand in OWN_BRANDS else brand_cli(root)
    contact = (opts["--source-contact"] or "").strip()
    if brand not in OWN_BRANDS and not contact:
        die(f"a {brand} build's list needs --source-contact <text>: who gives a copy of the source on request "
            "(the partner's own contact; never K2's)")
    if brand in OWN_BRANDS and contact:
        die("--source-contact is for a partner's list; K2's own lists point to K2's source")
    why = own_contact(root, contact) if contact else None
    if why:
        die(f"--source-contact {contact!r} is K2's own contact ({why}): a {brand} list gives the partner's own")
    metadata = json.loads(pathlib.Path(opts["--metadata"]).read_text()) if opts["--metadata"] else None
    names = {n for n, _ in runs}
    # The desktop app: SHIPPED's src-tauri program (third-party-notices.sh
    # passes its name), never a package name taken for granted. A list for
    # the app carries its JavaScript: without the renderer's
    # module graphs it would lose the licence texts the app ships.
    app_program = opts["--app-program"]
    if app_program and app_program in names and not npm_runs:
        die(f"this list is for the desktop app ({app_program}) but has no JavaScript half: generate it with "
            "--npm-modules (third-party-notices.sh build does), or leave the app out (-p)")
    scope = Scope(graph_dirs(metadata, root, names) if metadata else None,
                  app=metadata is None or bool(npm_runs) or app_program in names, brand=brand, product=product,
                  contact=contact or None)
    crates, texts, own, errs = merge(runs, deny)
    if errs:
        for e in errs:
            print(f"notices gate: {e}", file=sys.stderr)
        die(f"the gate refused {len(errs)} finding(s); nothing written")
    # Code vendored from others that cargo-about skips as private
    # (publish = false under vendor/ or third_party/): listed, gated and
    # carrying its licence and NOTICE files like any crate.
    vend = []
    if opts["--metadata"]:
        sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
        import npm_notices
        allow = set(deny.get("licenses", {}).get("allow", []))
        for p in vendored_private(metadata, root, names):
            key = crate_key(p)
            if key in crates:
                continue
            expr = (p.get("license") or "").strip()
            label = f"{key[0]} {key[1]} (vendored, publish = false)"
            if not expr:
                errs.append(f"{label}: no licence expression in its manifest")
            elif not npm_notices.spdx_ok(expr, allow):
                errs.append(f"{label}: {expr!r} is not met by deny.toml's allowlist")
            crates[key] = {"pkg": p, "expr": expr or "Unknown", "programs": set()}
            vend.append(key)
        if errs:
            for e in errs:
                print(f"notices gate: {e}", file=sys.stderr)
            die(f"the gate refused {len(errs)} finding(s); nothing written")
    taken = {}
    for t in texts.values():
        for k in t["used"]:
            taken.setdefault(k, set()).add(t["id"])
    bundled = load_bundled(root / "scripts/notices/bundled.toml")
    bundled_out = []
    shipped, partner_left = shipped_files(crates, root), []
    if PARTNER_CLI:
        shipped, partner_left = partner_leave_out(shipped, crates, root)
    files, extras, dropped, sys_parts, ferrs = select_files(crates, shipped, taken, bundled,
                                                    deny.get("graph", {}).get("targets", []), own,
                                                    {id_family(a) for a in deny.get("licenses", {}).get("allow", [])},
                                                    partial=opts["--partial"] == "yes", rows_out=bundled_out)
    ferrs += partner_refusals(crates, bundled, deny.get("graph", {}).get("targets", []), brand_id(root))
    if ferrs:
        for e in ferrs:
            print(f"notices gate: {e}", file=sys.stderr)
        die(f"the gate refused {len(ferrs)} finding(s); nothing written")
    native = []
    if opts["--metadata"]:
        native = bundled_code(crates, json.loads(pathlib.Path(opts["--metadata"]).read_text()), bundled)
        unsigned = [(k, w) for k, w, rows in native if not rows]
        for k, w in unsigned:
            print(f"notices bundled-code gate: {k[0]} {k[1]} {w}, and has no row signed off in scripts/notices/bundled.toml",
                  file=sys.stderr)
        if unsigned and os.environ.get("K2_NOTICES_ALLOW_UNSIGNED_BUNDLED") != "1":
            die(f"the bundled-code gate refused {len(unsigned)} crate(s): each part needs its licence sign-off in "
                "scripts/notices/bundled.toml first; nothing written")
    bare = [k for k in crates if k not in own and k not in files]
    clar = load_clarifications(cdir, bare)
    kinds = classify(crates, own, files, clar)
    missing = sorted(k for k, v in kinds.items() if v[0] == "missing")
    npm_part, npm_report, npm_plan = None, {}, []
    if npm_runs:
        sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
        import npm_notices
        entries, shiki_rows, shiki_texts, npm_report, nerrs, npm_plan = npm_notices.run(
            root, npm_runs, set(deny.get("licenses", {}).get("allow", [])), cdir,
            os.environ.get("K2_NOTICES_ALLOW_SHIKI_STOP") == "1")
        npm_part = (entries, shiki_rows, shiki_texts)
        npm_server = False
    elif metadata is None or "k2-daemon" in names:
        # The server list (no renderer build): the Zen libraries the daemon
        # embeds, by the same rows and checks as the app's list.
        sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
        import npm_notices
        zen, nerrs = npm_notices.zen_entries(root, set(deny.get("licenses", {}).get("allow", [])), ["daemon"])
        npm_part, npm_server = (zen, [], []), True
        npm_report = {"zen_lib_daemon": [f"{e['key'][0]} {e['key'][1]} ({e['expr']})" for e in zen]}
    else:
        # No daemon and no renderer in these programs: no JavaScript.
        nerrs, npm_server = [], False
    if opts["--plan"]:
        plan = []
        for k in sorted(k for k in bare if kinds[k][0] in ("missing", "upstream", "authors") or k in clar):
            pkg = crates[k]["pkg"]
            plan.append({"crate": k[0], "version": k[1], "expr": crates[k]["expr"], "repository": pkg.get("repository"),
                         "homepage": pkg.get("homepage"), "authors": pkg.get("authors") or [], **vcs_info(pkg)})
        plan += npm_plan
        pathlib.Path(opts["--plan"]).write_text(json.dumps(plan, indent=2) + "\n")
        print(f"notices: {len(plan)} crates need an upstream licence file -> {opts['--plan']}")
    if nerrs:
        for e in nerrs:
            print(f"notices npm gate: {e}", file=sys.stderr)
        die(f"the npm gate refused {len(nerrs)} finding(s); nothing written")
    if missing:
        for k in missing:
            print(f"notices gate: {k[0]} {k[1]} ({crates[k]['expr']}): ships no licence file and has no checked-in "
                  f"upstream one ({cdir}/{clarify_dir_name(k)}); fetch it: scripts/notices/third-party-notices.sh clarify",
                  file=sys.stderr)
        die(f"the gate refused {len(missing)} crate(s) with no notice of their own; nothing written")
    appendices = [read_appendix(root, rel) for rel, _t in APPENDICES]
    rows, serrs = load_sections(root, dict(zip((r for r, _t in APPENDICES), appendices)))
    if serrs:
        for e in serrs:
            print(f"notices sections gate: {e}", file=sys.stderr)
        die(f"the sections gate refused {len(serrs)} finding(s); nothing written")
    left_out = []
    appendices = [scope_appendix(rel, text, rows, scope, root, left_out) for (rel, _t), text in zip(APPENDICES, appendices)]
    shown = {k: list(v) for k, v in files.items()}
    for k, v in extras.items():
        shown.setdefault(k, []).extend(v)
    text, info = render(root, opts["--about-version"], runs, deny, crates, texts, shown, clar, kinds, appendices, npm_part, npm_server,
                        scope.partner)
    gerrs, mpl_skipped = mpl_source_gate(root, deny, crates, text, bool(npm_runs), scope)
    if scope.partner:
        # A partner's list never names K2 nor links Alakazam-211, in any
        # text, but for the allow-list's lines.
        for n, what, line in partner_leaks(root, text)[:10]:
            gerrs.append(f"line {n} {what} (a {brand} list names {product}; {PARTNER_ALLOW} lets through only "
                         f"reviewed upstream lines): {line.strip()[:120]}")
        for n in named_texts_missing(root, appendices[1], text):
            gerrs.append(f"the supplement says a {brand} list carries this file's text above, and it doesn't: {n}")
        # The MIT licence of the code itself, in section 7's opening: its
        # copyright line and its permission notice, together.
        i7 = text.find("\n7. NOTICE.md: the project's own notices, as they are\n")
        i8 = text.find("\n8. The notices no package's own files supply", i7 + 1)
        flat = re.sub(r"\s+", " ", text[i7:i8] if 0 <= i7 < i8 else "")
        mit = re.search(r"Copyright \(c\) [0-9 -]+ Alakazam Labs (.{0,200}?)" + re.escape(MIT_PERMISSION[0]), flat)
        if not mit or re.sub(r"\s+", " ", MIT_PERMISSION[1]) not in flat[mit.end():mit.end() + 1200]:
            gerrs.append(f"a {brand} list lacks the MIT licence of the code it is built from in section 7 (the "
                         "copyright line with the permission notice; LICENSE.md)")
    if gerrs:
        for e in gerrs:
            print(f"notices MPL source gate: {e}", file=sys.stderr)
        die(f"the MPL source gate refused {len(gerrs)} finding(s); nothing written")
    words = internal_words(text, info["verbatim"])
    if words:
        for n, w, line in words:
            print(f"notices words gate: line {n}: {w!r} (our own text, not an upstream licence): {line.strip()}", file=sys.stderr)
        die(f"the list would carry {len(words)} internal word(s) in its own text (our licence process, a card "
            "number, an email address); they belong in the gate's comments and the report; nothing written")
    pathlib.Path(opts["--out"]).write_text(text)
    notice_files = sorted(f"{k[0]} {k[1]} ({crates[k]['expr']}): {rel}" for k, fl in files.items()
                          for rel, _t, base in fl if pathlib.PurePosixPath(rel).name.upper().startswith("NOTICE"))
    notice_files += sorted(f"{k[0]} {k[1]} ({crates[k]['expr']}): {up} (upstream)" for k, cl in clar.items()
                           for up, *_r in cl["files"] if pathlib.PurePosixPath(up).name.upper().startswith("NOTICE"))
    count = {}
    for v in kinds.values():
        count[v[0]] = count.get(v[0], 0) + 1
    report = {
        "crates": len(crates),
        "licence_texts": len(texts),
        "files_beyond_the_licence_texts": info["extra"],
        "upstream_files": info["upstream"],
        "coverage": count,
        "notice_files": notice_files,
        "standard_text_only_before_the_rules": sorted(f"{k[0]} {k[1]}" for k in bare),
        "listed_under_an_option": [f"{k[0]} {k[1]} ({crates[k]['expr']}) -> {kinds[k][1]}" for k in info["options"]],
        "upstream_clarified": sorted(f"{k[0]} {k[1]}: {clar[k]['source']['repository']} at {clar[k]['source']['commit']}"
                                     for k in clar if clar[k]["files"]),
        "authors_only": [f"{k[0]} {k[1]} ({crates[k]['expr']}): {', '.join(crates[k]['pkg'].get('authors') or []) or 'no authors named'}"
                         for k in info["authors"]],
        "vendor_root": sorted(f"{k[0]} {k[1]}: {kinds[k][1]}" for k in kinds if kinds[k][0] == "vendor"),
        "left_out_untaken_option": dropped,
        "sys_bundled_parts": sys_parts,
        "bundled_code": [f"{k[0]} {k[1]}: {w}: " + ("; ".join(f"{r['part']} ({r['status']}, {r['signed_off']})" for r in rows)
                         if rows else "NO ROW SIGNED OFF") for k, w, rows in native],
        "mpl_rows_not_in_this_graph": mpl_skipped,
        "sections_left_out": left_out,
        "bundled_rows_not_in_this_list": bundled_out,
        "partner_files_left_out": partner_left,
        "brand": brand,
        "source_contact": contact or None,
        "mpl_text_alone": info["mpl_alone"],
        "combined_mpl_files": info["mpl_combined"],
        "vendored_unpublished": [f"{k[0]} {k[1]}" for k in vend],
        "path_crates": sorted(f"{k[0]} {k[1]}" for k in crates if k[2] == "path"),
        "programs": [n for n, _ in runs],
        **npm_report,
        "verbatim_lines": [list(sp) for sp in info["verbatim"]],
        "bytes": len(text.encode()),
        "sha256": hashlib.sha256(text.encode()).hexdigest(),
    }
    if opts["--report"]:
        pathlib.Path(opts["--report"]).write_text(json.dumps(report, indent=2) + "\n")
    print(f"notices: {report['crates']} crates, {report['licence_texts']} licence texts, {info['extra']} more shipped "
          f"files, {info['upstream']} upstream files; coverage {json.dumps(count, sort_keys=True)}; "
          f"{report['bytes']} bytes, sha256 {report['sha256']} -> {opts['--out']}")
    for n in report["notice_files"]:
        print(f"notices: NOTICE picked up: {n}")
    for n in report["authors_only"]:
        print(f"notices: authors only: {n}")
    print(f"notices: {len(dropped)} files of an option not taken left out (report: left_out_untaken_option)")
    for n in sys_parts:
        print(f"notices: -sys part: {n}")


def cmd_check_placeholder(path):
    got = pathlib.Path(path).read_bytes()
    if got != PLACEHOLDER.encode():
        die(f"{path} is not the placeholder. Git holds only the placeholder; a release build writes the real list "
            "and the tree goes back after (scripts/notices/third-party-notices.sh). "
            "Restore it: python3 scripts/notices/notices.py placeholder > resources/third-party-notices.txt")
    print(f"notices: {path} is the placeholder")


# The compressed copy each binary embeds (scripts/notices/rust/): this
# header, the stream's length (8 bytes, little-endian), the zlib stream.
EMBED_HEAD = b"THIRD-PARTY-NOTICES-Z1:"


def embed_blob(data):
    """The blob a build embeds for these bytes (as build_embed.rs writes it)."""
    import zlib
    z = zlib.compress(data, 9)
    return EMBED_HEAD + len(z).to_bytes(8, "little") + z


def embedded_lists(blob):
    """[(the decompressed bytes, or None, the compressed length)] for every
    compressed notices copy in a binary."""
    import zlib
    out, i = [], blob.find(EMBED_HEAD)
    while i >= 0:
        j = i + len(EMBED_HEAD)
        n = int.from_bytes(blob[j:j + 8], "little")
        try:
            out.append((zlib.decompress(blob[j + 8:j + 8 + n]), n))
        except zlib.error:
            out.append((None, n))
        i = blob.find(EMBED_HEAD, j)
    return out


def cmd_check_release(args):
    if not args:
        die("check-release <notices> [--asset <file>] [--embedded <bin>]...")
    path, rest = args[0], args[1:]
    data = pathlib.Path(path).read_bytes()
    errs = []
    if MARKER.encode() in data:
        errs.append(f"{path} is the placeholder: generate the list before the release build")
    lines = data.decode("utf-8", "replace").split("\n")
    if lines[0] != HEAD or lines[-2:] != [END, ""]:
        errs.append(f"{path} is not a generated list (no {HEAD!r} first line and {END!r} last line)")
    it = iter(rest)
    checked = 0
    for a in it:
        f = next(it, None) or die(f"{a} needs a file")
        blob = pathlib.Path(f).read_bytes()
        if a == "--asset":
            if blob != data:
                errs.append(f"{f} is not byte-identical to {path}")
        elif a == "--embedded":
            # Stored compressed: each copy decompressed, compared byte for byte.
            found = embedded_lists(blob)
            if MARKER.encode() in blob or any(t is not None and MARKER.encode() in t for t, _n in found):
                errs.append(f"{f} holds the placeholder marker: it was built before the list was generated")
            if not found:
                errs.append(f"{f} holds no compressed notices (scripts/notices/rust/): it does not hold the generated list")
            elif any(t != data for t, _n in found):
                errs.append(f"{f} does not hold the generated list's bytes (a compressed copy decompresses to other bytes)")
            else:
                print(f"notices: {f} holds the list compressed: {', '.join(str(n) for _t, n in found)} bytes "
                      f"for {len(data)}")
        else:
            die(f"unknown option {a}")
        checked += 1
    for e in errs:
        print(f"notices release check: {e}", file=sys.stderr)
    if errs:
        sys.exit(1)
    print(f"notices: {path} is a generated list ({len(data)} bytes, sha256 {hashlib.sha256(data).hexdigest()}); "
          f"{checked} file(s) hold it, none the placeholder")


def cmd_check_words(path, report):
    """A written list against the internal-words rule, its verbatim spans
    read from the report merge wrote with it."""
    text = pathlib.Path(path).read_text()
    rep = json.loads(pathlib.Path(report).read_text())
    if "verbatim_lines" not in rep:
        die(f"{report} has no verbatim_lines: it was not written with this list's merge")
    words = internal_words(text, [tuple(sp) for sp in rep["verbatim_lines"]])
    for n, w, line in words:
        print(f"{path}: line {n}: {w!r} (our own text, not an upstream licence): {line.strip()}")
    if words:
        sys.exit(1)
    print(f"notices: {path}: no internal word outside the {len(rep['verbatim_lines'])} verbatim upstream texts")


def main(argv):
    if not argv:
        die(__doc__.strip().split("\n\n")[1])
    cmd, args = argv[0], argv[1:]
    if cmd == "about-toml" and len(args) == 2:
        pathlib.Path(args[1]).write_text(about_toml(args[0]))
    elif cmd == "merge":
        cmd_merge(args)
    elif cmd == "placeholder" and not args:
        sys.stdout.write(PLACEHOLDER)
    elif cmd == "check-placeholder" and len(args) == 1:
        cmd_check_placeholder(args[0])
    elif cmd == "check-release":
        cmd_check_release(args)
    elif cmd == "embed-blob" and len(args) == 2:
        pathlib.Path(args[1]).write_bytes(embed_blob(pathlib.Path(args[0]).read_bytes()))
    elif cmd == "check-words" and len(args) == 2:
        cmd_check_words(*args)
    else:
        die(f"unknown command or arguments: {' '.join(argv)}")


if __name__ == "__main__":
    main(sys.argv[1:])
