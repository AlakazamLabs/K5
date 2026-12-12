"""The npm half of the third-party notices: the JavaScript the app's web
interface bundles, from Vite's own production build (vite-modules.mjs:
every module ID Rollup placed in a chunk), mapped to packages and
versions, checked against bun.lock, plus what scripts/notices/npm.toml
adds by hand (the prebuilt Mermaid, and DOMPurify inside it) and the Zen
widget library (src/shared/zen-lib.json). notices.py merges it into the
one list.

Each package: its licence (package.json, or the one npm.toml
settles), every licence, copyright and NOTICE file it ships (the same
rules as the crates), or its checked-in upstream files
(scripts/notices/clarify/npm__<name>@<version>). The gate: a licence off
deny.toml's allowlist, a package not in bun.lock, a package npm.toml names
build-time only, a package with no notice of its own, and every shiki
grammar or theme whose licence is not on the allowlist (those stop
until the licence is settled).
"""

import json
import os
import pathlib
import re
import tomllib

import notices as N

NM = "/node_modules/"

# Recorded interpretations: a licence id off deny.toml's allowlist that is
# taken to meet it for one shiki grammar, at one pinned commit, and nowhere
# else. This is not an allowlist change: deny.toml stays as it is, and any
# other grammar with the same id still stops.
#   apache: BSD-2-Clause-Views (BSD-2-Clause plus the FreeBSD "views and
#   conclusions" sentence), read as "BSD".
SHIKI_INTERPRETATIONS = {
    ("grammar", "apache", "https://github.com/colinta/ApacheConf.tmLanguage",
     "1fdb47b6fe2cea20cfedbc522bff3ff1ed656c07", "BSD-2-Clause-Views"),
}
# The grammars accepted by name, unmodified, each at its one pinned commit
# and under its one licence: the TextMate bundle grant (a bundle README's
# licence section) and MPL-2.0, with the text shipped verbatim. Not an
# allowlist change either: any other grammar under the same licence, or this
# one at another commit, still stops.
TEXTMATE_GRANT = "LicenseRef-TextMate-bundle-grant"
SHIKI_OWNER_ACCEPTED = {
    ("grammar", "abap", "https://github.com/pvl/abap.tmbundle", "92e17e62a9449d2a6f87bfb30b4f920986c24018", TEXTMATE_GRANT),
    ("grammar", "applescript", "https://github.com/textmate/applescript.tmbundle", "4947cad7494eba084c21cfe04689b4efce96700f", TEXTMATE_GRANT),
    ("grammar", "erb", "https://github.com/textmate/ruby.tmbundle", "ecf0f1df23984bcff9b51552e35d9696cb0d9539", TEXTMATE_GRANT),
    ("grammar", "logo", "https://github.com/textmate/logo.tmbundle", "3205e987ed2a2aa11accdd55a7d094832441f89c", TEXTMATE_GRANT),
    ("grammar", "mipsasm", "https://github.com/textmate/mips.tmbundle", "eb7601016a109bf912a48a1c21988f3c4a59fb3a", TEXTMATE_GRANT),
    ("grammar", "po", "https://github.com/textmate/gettext.tmbundle", "08bb69558d82ada8d4f36b8869f871ce69014749", TEXTMATE_GRANT),
    ("grammar", "ssh-config", "https://github.com/textmate/ssh-config.tmbundle", "212a0000c50e0c877303b2c4fcead539d2af2670", TEXTMATE_GRANT),
    ("grammar", "toml", "https://github.com/textmate/toml.tmbundle", "e82b64c1e86396220786846201e9aa3f0a2d9ca2", TEXTMATE_GRANT),
    ("grammar", "bird2", "https://github.com/bird-chinese-community/BIRD-tm-language-grammar", "1aa378ed0add766bee2271acece94d5068cf3de9", "MPL-2.0"),
    ("grammar", "hcl", "https://github.com/hashicorp/syntax", "2ec7cd10c9d6134e836bf85eb0f5aa010512bff4", "MPL-2.0"),
    ("grammar", "terraform", "https://github.com/hashicorp/syntax", "cc2b4d4fe389f14b8a13937f4e0d7b2811b57588", "MPL-2.0"),
}
# The authors-only rule for a shiki grammar whose licence is named only in
# its metadata (a package.json field or a README line, no licence file):
# the licence's standard text with this line as its copyright line.
STANDARD_COPYRIGHT = "Copyright (c) <year> <copyright holders>"


def spdx_ok(expr, allow):
    """Whether an SPDX expression can be met from the allowlist: an OR
    needs one side, an AND both. A name that isn't an id never passes."""
    toks = re.findall(r"\(|\)|[A-Za-z0-9.+-]+(?:\s+WITH\s+[A-Za-z0-9.+-]+)?", expr or "")
    pos = 0
    broken = False

    def atom():
        nonlocal pos, broken
        if pos >= len(toks) or toks[pos] in ("AND", "OR", ")"):
            broken = True
            return False
        t = toks[pos]
        pos += 1
        if t == "(":
            v = orx()
            if pos < len(toks) and toks[pos] == ")":
                pos += 1
            return v
        return re.sub(r"\s+", " ", t) in allow

    def andx():
        nonlocal pos
        v = atom()
        while pos < len(toks) and toks[pos] == "AND":
            pos += 1
            v = atom() and v
        return v

    def orx():
        nonlocal pos
        v = andx()
        while pos < len(toks) and toks[pos] == "OR":
            pos += 1
            v = andx() or v
        return v

    ok = orx()
    return bool(toks) and ok and pos == len(toks) and not broken


def package_licence(pj):
    lic = pj.get("license")
    if isinstance(lic, dict):
        lic = lic.get("type")
    if not lic and isinstance(pj.get("licenses"), list):
        lic = " OR ".join(x.get("type", "") if isinstance(x, dict) else str(x) for x in pj["licenses"])
    return (lic or "").strip()


def repo_of(pj):
    r = pj.get("repository")
    directory = ""
    if isinstance(r, dict):
        directory = r.get("directory", "") or ""
        r = r.get("url")
    if not r:
        return None, directory
    r = r.strip()
    m = re.match(r"^(?:github:)?([A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+)$", r)
    if m:
        r = f"https://github.com/{m.group(1)}"
    r = re.sub(r"^git\+", "", r)
    r = re.sub(r"^git://", "https://", r)
    r = re.sub(r"^ssh://git@", "https://", r)
    r = re.sub(r"^git@github\.com:", "https://github.com/", r)
    r = re.sub(r"\.git$", "", r.split("#")[0])
    return r, directory


def bun_lock_set(path):
    """(name, version) of every package bun.lock pins."""
    text = pathlib.Path(path).read_text()
    out = set()
    for m in re.finditer(r'^\s{4}"[^"]+": \["((?:@[^@"/]+/)?[^@"]+)@([^"]+)"', text, re.M):
        out.add((m.group(1), m.group(2)))
    return out


def package_dir(module_id):
    """The package folder a module ID is in, and the package's name."""
    i = module_id.lstrip("\0")
    if NM not in i:
        return None, None
    head, rest = i.rsplit(NM, 1)
    parts = rest.split("/")
    n = 2 if parts[0].startswith("@") else 1
    if len(parts) <= n:
        return None, None
    return head + NM + "/".join(parts[:n]), "/".join(parts[:n])


def load_config(root):
    p = pathlib.Path(root) / "scripts/notices/npm.toml"
    return tomllib.loads(p.read_text()) if p.is_file() else {}


def collect(root, module_files):
    """{key: info} for every package the builds bundle, key =
    (name, version, "npm"). Also the builds each is in, the modules
    outside node_modules that are not the app's own src/ (named in the
    report), and every shiki grammar and theme bundled."""
    pkgs, outside, shiki = {}, set(), {"langs": set(), "themes": set()}
    for build_name, path in module_files:
        doc = json.loads(pathlib.Path(path).read_text())
        if not isinstance(doc.get("modules"), list) or not isinstance(doc.get("manifest"), dict):
            N.die(f"{path}: not vite-modules.mjs output (no modules list or manifest)")
        for mid in doc["modules"]:
            d, name = package_dir(mid)
            if d is None:
                rel = mid.lstrip("\0")
                rel = os.path.relpath(rel, root) if rel.startswith("/") else rel
                if not rel.startswith(("src/", "sdk/")) and not rel.startswith(("rolldown/", "vite/")):
                    outside.add(rel)
                continue
            for kind in ("langs", "themes"):
                if f"{NM}@shikijs/{kind}/dist/" in mid:
                    shiki[kind].add(pathlib.PurePosixPath(mid.split(f"@shikijs/{kind}/dist/")[1]).stem)
            pj_path = pathlib.Path(d) / "package.json"
            if not pj_path.is_file():
                N.die(f"{mid}: no package.json at {d}")
            pj = json.loads(pj_path.read_text())
            key = (pj.get("name", name), pj.get("version", "?"), "npm")
            info = pkgs.setdefault(key, {"dir": pathlib.Path(d), "pj": pj, "builds": set()})
            info["builds"].add(build_name)
    return pkgs, sorted(outside), shiki


def notice_files(info):
    return [(rel, text, None) for rel, text in N.licence_files_in(info["dir"])]


def clarify_name(key):
    return "npm__" + key[0].replace("/", "__") + "@" + key[1]


def load_clarification(cdir, key):
    d = pathlib.Path(cdir) / clarify_name(key)
    if not (d / "SOURCE.toml").is_file():
        return None
    src = tomllib.loads((d / "SOURCE.toml").read_text())
    if src.get("crate") != key[0] or src.get("version") != key[1]:
        N.die(f"{d}/SOURCE.toml names {src.get('crate')} {src.get('version')}, not {key[0]} {key[1]}")
    files = []
    for f in src.get("file", []):
        p = d / f["stored"]
        raw = p.read_bytes()
        if N.hashlib.sha256(raw).hexdigest() != f.get("sha256"):
            N.die(f"{d}: {f['stored']} does not match its sha256 in SOURCE.toml")
        files.append((f["upstream_path"], N.clean(N.decode(raw)), f.get("repository", src["repository"]),
                      f.get("commit", src["commit"])))
    return {"source": src, "files": files, "dir": d}


def parse_excluded(path):
    """{(grammar|theme, id): entry} from scripts/notices/shiki-excluded.txt:
    `shiki <lang|theme> <id>: <licence> (<source>): <group>: <why>`, the
    format K2's renderer parses (src/renderer/lib/shiki-excluded.ts)."""
    out = {}
    path = pathlib.Path(path)
    if not path.is_file():
        return out
    for raw in path.read_text().split("\n"):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        m = re.match(r"^shiki (lang|theme) ([A-Za-z0-9][A-Za-z0-9._+#-]*): (.+)$", line)
        if not m or " (" not in m.group(3) or "): " not in m.group(3):
            N.die(f"{path}: unreadable line: {line}")
        rest = m.group(3)
        lic, _sep, tail = rest.partition(" (")
        source, _sep, note = tail.rpartition("): ")
        group, _sep, why = note.partition(": ")
        kind = "grammar" if m.group(1) == "lang" else "theme"
        out[(kind, m.group(2))] = {"kind": kind, "name": m.group(2), "license": lic, "source": source,
                                   "group": group, "why": why or lic}
    if not out:
        N.die(f"{path}: the list is empty")
    return out


def tm_metadata(index_js):
    """name -> {license, source} from tm-grammars' or tm-themes' index.js
    (a list of object literals, one key a line)."""
    out, cur = {}, {}
    for line in pathlib.Path(index_js).read_text().split("\n"):
        line = line.strip()
        if line == "{":
            cur = {}
        m = re.match(r"^(name|license|source|displayName):\s*'((?:[^'\\]|\\.)*)',?$", line)
        if m:
            cur[m.group(1)] = m.group(2)
        if line in ("},", "}") and "name" in cur:
            out[cur["name"]] = cur
            cur = {}
    return out


def tm_notice_sections(notice_text):
    """[(set of file stems, section text)] from tm-grammars' NOTICE."""
    secs = []
    for block in re.split(r"\n=+\n", notice_text):
        m = re.search(r"^Files:\s*(.+)$", block, re.M)
        if not m:
            continue
        stems = {pathlib.PurePosixPath(f.strip()).stem for f in m.group(1).split(",") if f.strip()}
        secs.append((stems, N.clean(block)))
    return secs


ZEN_DAEMON_TABLE = "crates/k2-daemon/src/zen_lib_bundled.rs"


def zen_entries(root, allow, builds):
    """The Zen widget library's bundled third-party rows of
    src/shared/zen-lib.json (K2's own kit, Alakazam Labs, left out), each
    with its licence file from src/renderer/zen-lib/, and the gate's
    findings. The one code path for both lists: the app's (desktop: the
    renderer bundles them) and the daemon's (k2-daemon embeds the same
    files, crates/k2-daemon/src/zen_lib_bundled.rs, and serves them to
    Gardens on every OS). Also cross-checks that table: every library it
    embeds has a bundled row here, and every bundled row is embedded."""
    root = pathlib.Path(root)
    errs, entries = [], []
    shown = {r["package"]: r["shown"] for r in load_config(root).get("ruling", []) if r.get("shown")}
    zen = json.loads((root / "src/shared/zen-lib.json").read_text())
    bundled = [lib for lib in zen.get("libs", []) if lib.get("source") == "bundled"]
    table = root / ZEN_DAEMON_TABLE
    if not table.is_file():
        errs.append(f"zen-lib: {ZEN_DAEMON_TABLE} is missing (the daemon's embedded Zen libraries)")
    else:
        embedded = set(re.findall(r'^\s*\("([^"]+@[^"]+)", "[^"]+", include_bytes!', table.read_text(), re.M))
        rows = {f"{lib['id']}@{lib['version']}" for lib in bundled}
        for k in sorted(embedded - rows):
            errs.append(f"zen-lib: {ZEN_DAEMON_TABLE} embeds {k}, which src/shared/zen-lib.json has no bundled row for")
        for k in sorted(rows - embedded):
            errs.append(f"zen-lib: src/shared/zen-lib.json's bundled row {k} is not embedded in {ZEN_DAEMON_TABLE}")
    for lib in bundled:
        if str(lib.get("copyright", "")).find("Alakazam Labs") >= 0:
            continue
        f = root / "src/renderer/zen-lib" / f"{lib['id']}@{lib['version']}" / lib["licenseFile"]
        if not f.is_file():
            errs.append(f"zen-lib: {lib['id']} {lib['version']}: {f} is missing")
            continue
        lic = lib["license"]
        if not spdx_ok(lic, allow) and lic != "OFL-1.1":
            errs.append(f"zen-lib: {lib['id']} {lib['version']}: {lic!r} is not met by the allowlist")
        entries.append({"key": (lib["id"], lib["version"], "zen"), "expr": lic, "shown": shown.get(lib["id"]),
                        "link": f"the Zen widget library (zen-lib/{lib['id']}@{lib['version']})",
                        "builds": list(builds), "files": [(f"zen-lib/{lib['id']}@{lib['version']}/{lib['licenseFile']}", N.clean(N.decode(f.read_bytes())), None)],
                        "clar": None})
    return entries, errs


def run(root, module_files, allow, cdir, allow_unruled):
    """Everything the npm half adds: (packages, texts, report, errors,
    plan). See the module's docstring."""
    root = pathlib.Path(root)
    cfg = load_config(root)
    rulings = {r["package"]: r for r in cfg.get("ruling", [])}
    build_only = set(cfg.get("build_only", []))
    lock = bun_lock_set(root / "bun.lock")
    pkgs, outside, shiki = collect(root, module_files)
    errs, plan, entries = [], [], []
    report = {"npm_packages": len(pkgs), "npm_outside_node_modules": outside, "npm_rulings_applied": [],
              "npm_upstream_clarified": [], "npm_authors_only": [], "npm_left_out_untaken_option": []}
    for key, info in sorted(pkgs.items()):
        name, version, _ = key
        pj = info["pj"]
        label = f"{name} {version}"
        if name in build_only:
            errs.append(f"{label}: scripts/notices/npm.toml says it is build-time only, but the build bundles it: it needs a licence ruling")
        if (name, version) not in lock:
            errs.append(f"{label}: the build bundles it, but bun.lock does not pin {name}@{version}")
        expr = orig = package_licence(pj)
        ruling = rulings.get(name)
        shown = None
        if ruling and (not ruling.get("versions") or version in ruling["versions"]):
            report["npm_rulings_applied"].append(f"{label}: {expr or '(none)'} -> {ruling['license']} ({ruling['signed_off']})")
            expr = ruling["license"]
            shown = ruling.get("shown")
        if not expr:
            errs.append(f"{label}: no licence in its package.json and no ruling in scripts/notices/npm.toml")
        elif not spdx_ok(expr, allow):
            errs.append(f"{label}: {expr!r} is not met by deny.toml's allowlist (it needs a licence ruling in scripts/notices/npm.toml first)")
        files = notice_files(info)
        # As for the crates: a copyleft or off-list file of an option not taken stays out.
        if " OR " in f" {orig} " and files:
            took = {N.id_family(i) for i in N.lic_ids(expr) if spdx_ok(i, allow)}
            fams = {N.id_family(i) for i in N.lic_ids(orig)}
            allowed = {N.id_family(a) for a in allow}
            kept = []
            for rel, text, base in files:
                fam = N.file_family(rel, text)
                if fam and fam in fams and fam not in took and fam not in allowed and not (N.body_families(text) & took):
                    report["npm_left_out_untaken_option"].append(f"{label} ({orig}, listed under {expr}): {rel} left out ({fam})")
                    continue
                kept.append((rel, text, base))
            files = kept or files
        clar = None
        if not files:
            clar = load_clarification(cdir, key)
            if clar is None:
                repo, directory = repo_of(pj)
                plan.append({"crate": name, "version": version, "expr": expr, "repository": repo, "homepage": pj.get("homepage"),
                             "authors": [pj["author"]["name"] if isinstance(pj.get("author"), dict) else pj.get("author") or ""],
                             "sha1": pj.get("gitHead"), "path_in_vcs": directory, "dir": clarify_name(key)})
                errs.append(f"{label} ({expr}): ships no licence file and has no checked-in upstream one "
                            f"({cdir}/{clarify_name(key)}); fetch it: scripts/notices/third-party-notices.sh clarify")
            elif clar["files"]:
                report["npm_upstream_clarified"].append(f"{label}: {clar['source']['repository']} at {clar['source']['commit']}")
            else:
                report["npm_authors_only"].append(f"{label} ({expr}): {pj.get('author')}")
        repo, _d = repo_of(pj)
        entries.append({"key": key, "expr": expr, "link": repo or pj.get("homepage") or f"https://www.npmjs.com/package/{name}/v/{version}",
                        "builds": sorted(info["builds"]), "files": files, "clar": clar, "shown": shown})
    # By hand: npm.toml's [[hand]] entries and the Zen widget library.
    for h in cfg.get("hand", []):
        files = []
        for f in h.get("licence_files", []):
            p = root / f
            if not p.is_file():
                errs.append(f"npm.toml: {h['name']} {h['version']}: {f} is not in the tree")
                continue
            files.append((f, N.clean(N.decode(p.read_bytes())), None))
        if not spdx_ok(h["license"], allow):
            errs.append(f"npm.toml: {h['name']} {h['version']}: {h['license']!r} is not met by the allowlist")
        entries.append({"key": (h["name"], h["version"], "hand"), "expr": h["license"], "link": h["link"],
                        "builds": h.get("builds", ["desktop", "web"]), "files": files, "clar": None, "note": h.get("note"),
                        "shown": (rulings.get(h["name"]) or {}).get("shown")})
    zen, zerrs = zen_entries(root, allow, ["desktop"])
    entries += zen
    errs += zerrs
    # Shiki: every bundled grammar and theme, with its licence (tm-grammars / tm-themes metadata, checked in).
    # Two checked-in files settle the ones tm-grammars records no permissive
    # licence for: scripts/notices/shiki-resolved.toml (the upstream licence
    # read at the pinned commit, its text under clarify/), and
    # scripts/notices/shiki-excluded.txt (what the renderer must not bundle;
    # K2's renderer reads the same file). A left-out grammar or theme in the
    # Vite module graph always fails: no allowance covers it.
    sh = cfg.get("shiki", {})
    resolved = {(r["kind"], r["name"]): r for r in tomllib.loads((root / "scripts/notices/shiki-resolved.toml").read_text()).get("resolved", [])} \
        if (root / "scripts/notices/shiki-resolved.toml").is_file() else {}
    left_out = parse_excluded(root / "scripts/notices/shiki-excluded.txt")
    for key in set(resolved) & set(left_out):
        errs.append(f"shiki {key[0]} {key[1]}: both resolved (shiki-resolved.toml) and left out (shiki-excluded.txt)")
    shiki_rows, shiki_texts = [], []
    report["shiki_left_out"] = [f"{e['kind']} {e['name']}: {e['group']} ({e['why']})" for e in sorted(left_out.values(), key=lambda e: (e["kind"], e["name"]))]
    for kind, meta_key in (("langs", "grammars"), ("themes", "themes")):
        if not shiki[kind]:
            continue
        m = sh.get(meta_key)
        if not m:
            errs.append(f"the build bundles shiki {kind}, but scripts/notices/npm.toml has no [shiki.{meta_key}]")
            continue
        d = pathlib.Path(cdir) / f"npm__{m['package']}@{m['version']}"
        idx, notice = d / "package__index.js", d / "package__NOTICE"
        if not idx.is_file() or not notice.is_file():
            errs.append(f"shiki {kind}: {m['package']} {m['version']}'s index.js and NOTICE are not checked in ({d}); fetch them: clarify")
            continue
        meta = tm_metadata(idx)
        secs = tm_notice_sections(N.decode(notice.read_bytes()))
        used = set()
        single = "grammar" if kind == "langs" else "theme"
        for stem in sorted(shiki[kind]):
            md = meta.get(stem, {})
            lic, source = md.get("license", "NOASSERTION"), md.get("source", "?")
            if (single, stem) in left_out:
                e = left_out[(single, stem)]
                errs.append(f"shiki {kind[:-1]} {stem}: the Vite module graph has it, but scripts/notices/shiki-excluded.txt "
                            f"leaves it out ({e['group']}: {e['why']}): the renderer must not bundle it")
                continue
            r = resolved.get((single, stem))
            if r:
                lic, source = r["license"], f"{r['repository']} at {r['commit']} ({r['read_from']})"
                cd = pathlib.Path(cdir) / r["clarify"]
                src = cd / "SOURCE.toml"
                if not src.is_file():
                    errs.append(f"shiki {single} {stem}: its licence text is not checked in ({cd})")
                    continue
                evidence = []
                for f in tomllib.loads(src.read_text()).get("file", []):
                    if not (cd / f["stored"]).is_file():
                        errs.append(f"shiki {single} {stem}: {cd / f['stored']} is missing")
                        continue
                    raw = (cd / f["stored"]).read_bytes()
                    if N.hashlib.sha256(raw).hexdigest() != f["sha256"]:
                        errs.append(f"shiki {single} {stem}: {cd / f['stored']} does not match its sha256")
                        continue
                    evidence.append(f["upstream_path"])
                    if not r.get("authors_only"):
                        where = f"{f['upstream_path']}, its {f['section'].lstrip('# ')} section," if f.get("section") else f["upstream_path"]
                        shiki_texts.append((f"{stem} ({single}): {where} at {r['commit']}", N.clean(N.decode(raw))))
                if r.get("authors_only"):
                    # Named only in metadata: the checked-in file stays the
                    # evidence (sha256-pinned above); the list carries the
                    # project's link and the licence's full standard text.
                    if r["license"] != "MIT":
                        errs.append(f"shiki {single} {stem}: the authors-only rule is written for MIT, not {r['license']}")
                    elif r["read_from"] not in evidence:
                        errs.append(f"shiki {single} {stem}: its evidence, {r['read_from']}, is not checked in ({cd})")
                    else:
                        lines = [r["repository"]] + ([f"Forked from {r['forked_from']}"] if r.get("forked_from") else [])
                        shiki_texts.append((f"{stem} ({single}): {r['license']}, named only in {r['read_from']} at {r['commit']}",
                                            {"standard": r["license"], "project": r["authors_only"], "lines": lines}))
            ok = spdx_ok(lic, allow)
            if r and not ok and (single, stem, r["repository"], r["commit"], lic) in SHIKI_INTERPRETATIONS:
                ok = True
                report.setdefault("shiki_interpretations", []).append(f"{single} {stem}: {lic} at {r['commit']}")
            if r and not ok and (single, stem, r["repository"], r["commit"], lic) in SHIKI_OWNER_ACCEPTED:
                ok = True
                report.setdefault("shiki_owner_accepted", []).append(f"{single} {stem}: {lic} at {r['commit']}")
            shiki_rows.append({"kind": kind, "name": stem, "license": lic, "source": source, "ok": ok,
                               "note": (r or {}).get("list_note")})
            if not ok:
                msg = f"shiki {kind[:-1]} {stem}: {lic} ({md.get('source', 'no source recorded')}): not permissive, stop: needs a licence ruling"
                if allow_unruled:
                    report.setdefault("npm_shiki_stopped", []).append(msg)
                else:
                    errs.append(msg)
            if not r:
                for i, (stems, text) in enumerate(secs):
                    if stem in stems:
                        used.add(i)
        shiki_texts += [(f"{m['package']} {m['version']} NOTICE", secs[i][1]) for i in sorted(used)]
    # The left-out set is in the report only (shiki_left_out): a notices file
    # lists only what ships.
    for (k, n), e in sorted(left_out.items()):
        if n not in shiki["langs" if k == "grammar" else "themes"]:
            report.setdefault("shiki_left_out_not_bundled", []).append(f"{k} {n}")
    report["shiki"] = [f"{r['kind'][:-1]} {r['name']}: {r['license']} ({r['source']})" for r in shiki_rows]
    return entries, shiki_rows, shiki_texts, report, errs, plan


def render(entries, shiki_rows, shiki_texts, known_texts, standard_texts, server=False, once=None, daemon="k2-daemon"):
    once = once or N.Once()
    if server:
        # A list made without the renderer's builds (a daemon's, k2-node's
        # or k5's own): the JavaScript the daemon itself carries.
        out = [N.RULE, "6. The Zen widget library's JavaScript (in the daemon)", N.RULE, ""]
        out += N.wrap(f"The third-party JavaScript libraries {daemon} carries and serves to Gardens, each once, with its "
                      "licence; then every licence file they ship, each distinct text once.")
    else:
        out = [N.RULE, "6. The app's JavaScript (its web interface)", N.RULE, ""]
    out += [] if server else N.wrap("What the renderer's production builds bundle (desktop: the app; web: the hosted web client), from "
                  "Vite's own build output, each package once; the prebuilt Mermaid and the Zen widget library are "
                  "added by hand. Then every licence, copyright and NOTICE file they ship, each distinct text once, "
                  "the upstream files of the packages that ship none, and every shiki grammar and theme with its licence.")
    out.append("")
    for e in sorted(entries, key=lambda e: (e["key"][0].lower(), e["key"][1])):
        name, version, kind = e["key"]
        where = "+".join(e["builds"])
        out.append(f"{name} {version}  {e.get('shown') or e['expr']}  {e['link']}  [{where}]")
        if e.get("note"):
            out.append(f"    {e['note']}")
        if e["clar"] and e["clar"]["files"]:
            out.append(f"    licence files from {e['clar']['source']['repository']} at {e['clar']['source']['commit']}")
        elif e["clar"]:
            out.append(f"    no licence file in the package or upstream ({e['clar']['source'].get('note', '')})")
    out.append("")
    texts = {}
    for e in entries:
        label = f"{e['key'][0]} {e['key'][1]}"
        for rel, text, _b in e["files"]:
            if text in known_texts:
                continue
            texts.setdefault(text, []).append(f"{label}: {rel}")
        if e["clar"]:
            for up, text, repo, commit in e["clar"]["files"]:
                texts.setdefault(text, []).append(f"{label}: {up}, from {repo} at {commit}")
    for text in sorted(texts, key=lambda t: (sorted(texts[t]), t)):
        out.append(N.THIN)
        out += N.wrap("From " + "; ".join(sorted(texts[text])))
        out += [""] + once.emit(f"section 6, from {sorted(texts[text])[0]}", text)
    if shiki_rows:
        out += [N.THIN, "Shiki's grammars and themes, as bundled (licences from tm-grammars and tm-themes, or read",
                "upstream at the pinned commit). They are not edited, but they ship converted: tm-grammars",
                "turns each into JSON, shiki wraps it in a JavaScript module, and the build bundles it, so",
                "comments and metadata are dropped and the regular expressions rewritten into shorter forms:", ""]
        for r in shiki_rows:
            out.append(f"  {'grammar' if r['kind'] == 'langs' else 'theme'} {r['name']}  {r['license']}  {r['source']}")
            if r.get("note"):
                out.append(f"      {r['note']}")
        out.append("")
        for title, text in shiki_texts:
            if isinstance(text, dict):
                std = standard_texts.get(text["standard"])
                if std is None:
                    N.die(f"shiki {title}: no standard {text['standard']} text in the crates' licence texts for the authors-only rule")
                body = std.split("\n")
                at = [i for i, line in enumerate(body) if line.strip() == STANDARD_COPYRIGHT]
                if len(at) != 1:
                    N.die(f"shiki {title}: the standard {text['standard']} text has {len(at)} lines {STANDARD_COPYRIGHT!r}, not one")
                # The standard text verbatim, and our copyright line in it.
                head, tail = "\n".join(body[:at[0]]), "\n".join(body[at[0] + 1:]).rstrip("\n")
                out += [N.THIN, f"From {title}:", *text["lines"], ""]
                if at[0] > 0:
                    out.append(N.Verbatim(head))
                out.append(f"Copyright (c) the {text['project']} contributors")
                if tail:
                    out.append(N.Verbatim(tail))
                out.append("")
                continue
            out += [N.THIN, f"From {title}:", ""] + once.emit(f"section 6, {title}", text)
    return out
