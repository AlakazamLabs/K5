#!/usr/bin/env python3
"""count.py: the final run's counter. Reads what the jobs left (JUnit, vitest JSON, tests/cli result rows,
the logs' "FR " lines) and counts it; an exit code is never read as a result.

  count.py report <run dir>             report.md + report.json in <run dir>; exit 0 only when GREEN
  count.py failed <run dir> <brand>     the brand's NEW red Rust tests from its shards, one
                                        "<archive>\\t<binary-id>\\t<test>" line each (for the retry job)
  count.py check-known [FILE]           validate a known-reds.tsv (exit 1 on any bad row)
  count.py selftest                     feed every way a part can fail or go unrun; each must be RED

GREEN needs all of: at least one planned job; every planned job sent; every job finished with its
"FR JOB DONE"; every shard's results present and as many tests counted as nextest listed for it; every
one-process binary reporting its result line and its full count; no red that isn't on known-reds.tsv
(or, for web, red on the base run with the same first error line); no expired known-red row; a valid
known-reds.tsv. Anything not met is RED, and the report says which."""
import glob
import json
import os
import re
import shutil
import sys
import tempfile
import time
import xml.etree.ElementTree as ET
from collections import defaultdict

HERE = os.path.dirname(os.path.abspath(__file__))
RUST_PARTS = ["daemon-unit", "daemon-int", "core", "crates", "features"]
PART_ORDER = RUST_PARTS + ["one-process", "one-process-sets", "one-process-new", "cli", "web", "web-typecheck", "mac-core", "mac-crates", "mac-keychain", "gates"]
KNOWN_PARTS = set(PART_ORDER)
INFO_PARTS = {"one-process-new"}   # shown, counted, never gating (no baseline yet)


# ---------------------------------------------------------------- helpers
def rust_part(archive, binary_id):
    if archive == "features" or archive.startswith("feat-"):
        return "features"
    if archive == "mac":
        return "mac-core"
    crate, _, rest = binary_id.partition("::")
    if crate == "k2-daemon":
        return "daemon-unit" if (not rest or rest.startswith("bin/")) else "daemon-int"
    if crate == "k2-core":
        return "core"
    return "crates"


def base_release(v):
    """0.47.7-rc.2 -> (0, 47, 7): a pre-release of X.Y.Z is already X.Y.Z for expiry."""
    m = re.match(r"^v?(\d+)\.(\d+)\.(\d+)(?:[-+].*)?$", (v or "").strip())
    if not m:
        raise ValueError(f"not a version: {v!r}")
    return tuple(int(x) for x in m.groups())


def norm_msg(m, version=""):
    """The first line of a failure, with paths, dates, times, line numbers and the version made neutral,
    so the same failure compares equal across runs."""
    line = next((x.strip() for x in (m or "").splitlines() if x.strip()), "")
    line = re.sub(r"(?:file://)?/(?:private/|var/|Users/|home/|tmp/|work/)[^\s'\"`),\\]*", "<path>", line)
    line = re.sub(r"\b\d{4}-\d\d-\d\d(?:[T ]\d\d:\d\d(?::\d\d(?:\.\d+)?)?Z?)?", "<date>", line)
    line = re.sub(r"\b(?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)[a-z]* \d{1,2}(?:, \d{4})?\b", "<date>", line)
    # A relative age a page shows ("69d ago", glued to the text before it): the base was made on
    # another day. Before the time rule, which would read "59s" as a duration; the unit is kept.
    line = re.sub(r"(?<![\d.])\d+ ?(mo|[smhdwy]) ago", r"<n>\1 ago", line)
    line = re.sub(r"\b\d+(?:\.\d+)? ?(?:ms|s|seconds|milliseconds)\b", "<time>", line)
    line = re.sub(r":\d+:\d+\b", ":<line>", line)
    line = re.sub(r"\bline \d+\b", "line <line>", line)
    return line.replace(version, "<version>") if version else line


def web_path(name):
    """A vitest file name relative to the checkout (every job checks out at /work/src)."""
    return re.sub(r"^.*?/work/src/", "", name or "")


def fmt_secs(s):
    s = int(s or 0)
    sign = "-" if s < 0 else ""
    s = abs(s)
    return f"{sign}{s // 3600}h{s % 3600 // 60:02d}m" if s >= 3600 else f"{sign}{s // 60}m{s % 60:02d}s"


# ---------------------------------------------------------------- known reds
def load_known(path, version):
    """(active rows, expired rows, errors). A row: part, brand, name, reason, fix item, expiry X.Y.Z,
    optional 7th column why:<regex> that the failure's first line must match."""
    rows, expired, errors = [], [], []
    if not version:
        errors.append("the run has no version (package.json at the commit): expiry can't be judged")
    for n, line in enumerate(open(path), 1):
        if not line.strip() or line.startswith("#"):
            continue
        c = line.rstrip("\n").split("\t")
        if len(c) < 6:
            errors.append(f"row {n}: needs 6 tab-separated columns (part, brand, name, reason, fix, expiry)")
            continue
        part, brand, name, reason, fix, expiry = c[:6]
        bad = []
        why = ""
        if len(c) > 6:
            if not c[6].startswith("why:") or not c[6][4:].strip():
                bad.append(f"the 7th column must be why:<regex>, not {c[6]!r}")
            why = c[6][4:]
        if len(c) > 7:
            bad.append("more than 7 columns")
        if part not in KNOWN_PARTS:
            bad.append(f"part {part!r} is not one of {sorted(KNOWN_PARTS)}")
        if brand not in ("k2", "k5", "*"):
            bad.append(f"brand {brand!r} is not k2, k5 or *")
        if not name.strip() or not reason.strip() or not fix.strip():
            bad.append("name, reason and fix item are all needed")
        try:
            exp = base_release(expiry)
            if not re.match(r"^\d+\.\d+\.\d+$", expiry):
                bad.append(f"expiry {expiry!r} must be X.Y.Z")
        except ValueError:
            exp = None
            bad.append(f"expiry {expiry!r} must be X.Y.Z")
        rx = None
        if name.startswith("re:"):
            pat = name[3:]
            # One script, then at most one group of modes: ^name[.]sh (bash|binary)
            if part != "cli" or not re.fullmatch(r"\^[A-Za-z0-9_]+(?:\[\.\]|\\\.)sh (?:\((?:[a-z]+\|)*[a-z]+\))?\$?", pat):
                bad.append("re: rows are for tests/cli only, anchored on one script: re:^name[.]sh <mode regex>")
            else:
                try:
                    rx = re.compile(pat)
                except re.error as e:
                    bad.append(f"re: {e}")
        try:
            why_rx = re.compile(why) if why else None
        except re.error as e:
            why_rx = None
            bad.append(f"why: {e}")
        if bad:
            errors.append(f"row {n}: " + "; ".join(bad))
            continue
        row = dict(part=part, brand=brand, name=name, rx=rx, why=why_rx, reason=reason, fix=fix, expiry=expiry, seen=0, row=n)
        try:
            gone = version and base_release(version) >= exp
        except ValueError:
            gone = False
            errors.append(f"version {version!r} is not X.Y.Z[-pre]")
        (expired if gone else rows).append(row)
    return rows, expired, errors


def match_known(rows, part, brand, name, msg=""):
    for k in rows:
        if k["part"] != part or k["brand"] not in (brand, "*"):
            continue
        hit = k["rx"].search(name) if k["rx"] else k["name"] == name
        if hit and (not k["why"] or k["why"].search(norm_msg(msg))):
            return k
    return None


def load_oneproc_baseline(path, version):
    """oneproc-baseline.tsv: the one-process reds of the sets with no earlier baseline, as a full proof
    recorded them. A header line "# gates-from X.Y.Z" is required: from that release on, a red in those
    sets that isn't a live row gates. Rows (tab-separated): brand, binary id, test, reason, expiry
    X.Y.Z (the release the red must be gone by; an expired row is RED, like known-reds.tsv).
    Returns (rows {(brand, bid, test): row}, gates_from, errors, expired rows)."""
    rows, gates_from, errors, expired = {}, None, [], []
    if not os.path.exists(path):
        return rows, None, [f"{os.path.basename(path)}: missing (it must exist, with its gates-from header)"], expired
    for n, line in enumerate(open(path), 1):
        if line.startswith("# gates-from"):
            m = re.match(r"^# gates-from (\d+\.\d+\.\d+)\s*$", line)
            if not m or gates_from:
                errors.append(f"oneproc-baseline.tsv line {n}: the header must be exactly one '# gates-from X.Y.Z'")
            else:
                gates_from = m.group(1)
            continue
        if line.startswith("#") or not line.strip():
            continue
        c = line.rstrip("\n").split("\t")
        if len(c) != 5 or c[0] not in ("k2", "k5") or not all(x.strip() for x in c) or not re.match(r"^\d+\.\d+\.\d+$", c[4]):
            errors.append(f"oneproc-baseline.tsv line {n}: needs brand (k2|k5), binary, test, reason, expiry X.Y.Z")
            continue
        row = dict(brand=c[0], bid=c[1], test=c[2], reason=c[3], expiry=c[4], line=n, seen=0)
        if version and base_release(version) >= base_release(c[4]):
            expired.append(row)
        else:
            rows[(c[0], c[1], c[2])] = row
    if not gates_from:
        errors.append("oneproc-baseline.tsv: no '# gates-from X.Y.Z' header")
    return rows, gates_from, errors, expired


def load_web_base(run, brand):
    """{name: normalised first error line} of a base run's web reds (--web-base), and its commit."""
    p = os.path.join(run, f"web-base-{brand}.json")
    if not os.path.exists(p):
        return None, None
    d = json.load(open(p))
    v = d.get("version") or ""
    names = {}
    for f, t, *m in d.get("failed", []):
        names[f"{web_path(f)} > {t}"] = norm_msg((m[0] if m else "")[:6000], v)
    for f, *m in d.get("filefail", []):
        names[f"{web_path(f)} (whole file)"] = norm_msg((m[0] if m else "")[:6000], v)
    return names, (d.get("commit") or "")[:10]


# ---------------------------------------------------------------- reading a run
def load_jobs(run):
    jobs = []
    p = os.path.join(run, "jobs.tsv")
    if not os.path.exists(p):
        return jobs
    # Jobs taken back while still queued and sent again elsewhere (same name): the later one counts.
    mp = os.path.join(run, "moved.tsv")
    moved = {l.split("\t")[0] for l in open(mp)} if os.path.exists(mp) else set()
    for line in open(p):
        if not line.strip() or line.startswith("#"):
            continue
        name, jid, kind, brand, part, slot, submitted = (line.rstrip("\n").split("\t") + [""] * 7)[:7]
        if jid in moved:
            continue
        d = os.path.join(run, "jobs", name)
        j = dict(name=name, id=jid, kind=kind, brand=brand, part=part, slot=slot, dir=d, submitted=int(submitted or 0), get={}, get_ok=False)
        if os.path.exists(os.path.join(d, "get.json")):
            try:
                g = json.load(open(os.path.join(d, "get.json")))
                if isinstance(g, dict) and g.get("state"):
                    j["get"], j["get_ok"] = g, True
            except ValueError:
                pass
        lp = os.path.join(d, "log.txt")
        j["log"] = open(lp, errors="replace").read() if os.path.exists(lp) else ""
        j["done"] = bool(re.search(r"^FR (JOB|BUILD) DONE", j["log"], re.M))
        fr = os.path.join(d, "fetch.rc")
        j["fetch_ok"] = not os.path.exists(fr) or open(fr).read().strip() == "0"
        jobs.append(j)
    return jobs


def find(j, pattern):
    return sorted(glob.glob(os.path.join(j["dir"], "**", pattern), recursive=True))


def read_list(path):
    out = []
    if path and os.path.exists(path):
        for line in open(path):
            bid, _, name = line.strip().partition(" ")
            if name:
                out.append((bid, name))
    return out


def junit_cases(path, archive):
    try:
        root = ET.parse(path).getroot()
    except (ET.ParseError, OSError):
        return None
    out = []
    for suite in root.iter("testsuite"):
        bid = suite.get("name", "")
        for case in suite.iter("testcase"):
            kids = {c.tag for c in case}
            st = "failed" if kids & {"failure", "error"} else "skipped" if "skipped" in kids else "passed"
            msg = ""
            for c in case:
                if c.tag in ("failure", "error"):
                    msg = (c.get("message") or c.get("type") or "") + "\n" + (c.text or "")[:400]
            out.append(dict(archive=archive, binary=bid, test=case.get("name", ""), status=st, secs=float(case.get("time") or 0), msg=msg))
    return out


# ---------------------------------------------------------------- counting
def collect(run):
    meta = json.load(open(os.path.join(run, "run.json"))) if os.path.exists(os.path.join(run, "run.json")) else {}
    jobs = load_jobs(run)
    planned = meta.get("planned", [])
    brands = sorted({j["brand"] for j in jobs if j["brand"]} | {p["brand"] for p in planned})
    rows = defaultdict(lambda: dict(passed=0, failed=0, known=0, skipped=0, ignored=0, missing=0, expected_shards=0, reported_shards=0))
    reds, slow, missing, leftout, oneproc_reds, problems, info = [], [], [], set(), [], [], []
    times = defaultdict(lambda: dict(jobs=0, busy=0, first=None, last=None, nodes=set()))
    kpath = os.path.join(run, "known-reds.tsv") if os.path.exists(os.path.join(run, "known-reds.tsv")) else os.path.join(HERE, "known-reds.tsv")
    known, expired, kerr = load_known(kpath, meta.get("version"))
    problems += [f"known-reds.tsv: {e}" for e in kerr]
    problems += [f"known-reds.tsv row {k['row']} expired (to be gone by {k['expiry']}): {k['name']} — remove the row or fix the red" for k in expired]
    web_base = {b: load_web_base(run, b) for b in brands}
    bp = os.path.join(run, "oneproc-baseline.tsv") if os.path.exists(os.path.join(run, "oneproc-baseline.tsv")) else os.path.join(HERE, "oneproc-baseline.tsv")
    op_base, op_gates_from, op_err, op_expired = load_oneproc_baseline(bp, meta.get("version"))
    problems += op_err
    problems += [f"oneproc-baseline.tsv line {r['line']} expired (to be gone by {r['expiry']}): {r['bid']} {r['test']}" for r in op_expired]
    gates_now = bool(op_gates_from and meta.get("version") and base_release(meta["version"]) >= base_release(op_gates_from))
    web_base_hit = defaultdict(set)
    if not planned:
        problems.append("the run planned no job (a typo in --parts or --brands, or an empty targeted run)")

    def miss(brand, part, job, why, parts=()):
        (info if part in INFO_PARTS else missing).append(dict(brand=brand, part=part, job=job, why=why))
        for p in parts:
            rows[(brand, p)]["expected_shards"] += 1

    def timing(part, brand, j):
        g, tm = j["get"], times[(brand, part)]
        tm["jobs"] += 1
        tm["busy"] += int(g.get("durationSecs") or 0)
        s, e = j["submitted"] or g.get("createdAt"), g.get("endedAt")
        if s:
            tm["first"] = s if tm["first"] is None else min(tm["first"], s)
        if e:
            tm["last"] = e if tm["last"] is None else max(tm["last"], e)
        if g.get("node"):
            tm["nodes"].add(g["node"])

    job_reds = defaultdict(int)

    def red(part, brand, name, job, msg="", extra="", archive=""):
        job_reds[job] += 1
        k = match_known(known, part, brand, name, msg)
        reason, fix = (k["reason"], k["fix"]) if k else ("", "")
        if k:
            k["seen"] += 1
        if not k and part == "web" and web_base.get(brand, (None,))[0] is not None and name in web_base[brand][0]:
            web_base_hit[brand].add(name)
            # The K5 suite's result files keep each message's first 6000 characters: compare as much.
            if web_base[brand][0][name] == norm_msg((msg or "")[:6000], meta.get("version") or ""):
                k = True
                reason, fix = f"red on the base {web_base[brand][1]} too, same first error line", "(old debt: see the base run)"
            else:
                extra = (extra + "; " if extra else "") + f"red on the base {web_base[brand][1]} too, but FOR ANOTHER REASON (base: {web_base[brand][0][name][:120]})"
        if not k:
            x = match_known(expired, part, brand, name, msg)
            if x:
                x["seen"] += 1
                extra = (extra + "; " if extra else "") + f"its known-red row {x['row']} EXPIRED at {x['expiry']}"
        rows[(brand, part)]["known" if k else "failed"] += 1
        reds.append(dict(part=part, brand=brand, name=name, job=job, msg=(msg or "")[:300], known=bool(k), reason=reason, fix=fix, note=extra, archive=archive))

    for j in jobs:
        if not j["fetch_ok"] and j["kind"] != "build":
            miss(j["brand"], j["kind"], j["name"], "its files could not be fetched (k5 compute fetch failed): its results can't be read whole")
    sent = {j["name"] for j in jobs}
    for pl in planned:
        if pl["name"] not in sent:
            parts = {"shard": RUST_PARTS, "oneproc": ["one-process"], "cli": ["cli"], "web": ["web"], "mac": ["mac-core"], "typecheck": ["web-typecheck"], "gates": ["gates"]}.get(pl["kind"], [])
            miss(pl["brand"], pl["kind"], pl["name"], "never sent (its build failed, or the submit was refused)", parts)

    # Pass 1: everything but the one-process runs, so pass 2 knows every shard's result.
    passed_in_shards, failed_in_shards, shards_ran = defaultdict(set), defaultdict(set), defaultdict(bool)
    totals = defaultdict(int)   # (brand, archive) -> tests listed over all shards
    named = defaultdict(set)    # brand -> archives the shards said they have
    targeted = meta.get("mode") == "targeted"
    for j in jobs:
        b, kind = j["brand"], j["kind"]
        for m in re.finditer(r"^FR LEFTOUT (.+)$", j["log"], re.M):
            if " | " not in m.group(1):
                leftout.add((m.group(1), f"({b})"))
        if kind == "build":
            timing("build", b, j)
            continue
        if kind == "shard":
            if not j["done"]:
                miss(b, "rust", j["name"], f"the job did not finish (state {j['get'].get('state') or 'unknown'})", RUST_PARTS)
                continue
            am = re.search(r"^FR ARCHIVES (.+)$", j["log"], re.M)
            if not am:
                miss(b, "rust", j["name"], "the shard didn't say which archives its build has", RUST_PARTS)
                continue
            for a in am.group(1).split():
                named[b].add(a)
                ex = find(j, f"expected-{a}.txt")
                expected = read_list(ex[0] if ex else None)
                totals[(b, a)] += len(expected)
                none_here = re.search(rf"^FR SUMMARY {a} none:", j["log"], re.M)
                # A partition that holds none of a small archive's tests: the shard says so and runs nothing.
                if none_here and not expected:
                    continue
                if not ex:
                    miss(b, f"rust {a}", j["name"], "no list of the shard's tests", ["features"] if a == "features" else RUST_PARTS[:4])
                    continue
                if not expected and a in ("main", "core", "ci"):
                    miss(b, "rust main", j["name"], "the shard listed 0 tests (an empty partition is a broken build or split)", RUST_PARTS[:4])
                    continue
                for bid, name in read_list((find(j, f"ignored-{a}.txt") or [None])[0]):
                    rows[(b, rust_part(a, bid))]["ignored"] += 1
                jf = find(j, f"junit-{a}.xml")
                cases = junit_cases(jf[0], a) if jf else None
                parts_here = {rust_part(a, bid) for bid, _ in expected}
                if cases is None:
                    if expected:
                        miss(b, f"rust {a}", j["name"], "no readable JUnit", sorted(parts_here))
                        for bid, _ in expected:
                            rows[(b, rust_part(a, bid))]["missing"] += 1
                    continue
                shards_ran[b] = True
                seen = set()
                for c in cases:
                    p = rust_part(a, c["binary"])
                    parts_here.add(p)
                    key = (c["binary"], c["test"])
                    seen.add(key)
                    if c["status"] == "passed":
                        rows[(b, p)]["passed"] += 1
                        passed_in_shards[b].add(key)
                    elif c["status"] == "skipped":
                        rows[(b, p)]["skipped"] += 1
                    else:
                        failed_in_shards[b].add(key)
                        red(p, b, f"{c['binary']} {c['test']}" + (f" [{a}]" if a.startswith("feat-") else ""), j["name"], c["msg"], archive=a)
                    slow.append((c["secs"], b, p, f"{c['binary']} {c['test']}"))
                for bid, name in set(expected) - seen:
                    rows[(b, rust_part(a, bid))]["missing"] += 1
                for p in parts_here:
                    rows[(b, p)]["expected_shards"] += 1
                    rows[(b, p)]["reported_shards"] += 1
                    timing(p, b, j)
        elif kind == "web":
            rows[(b, "web")]["expected_shards"] += 1
            timing("web", b, j)
            first = j["part"].startswith("1/")
            m = re.search(r"^FR WEB TYPECHECK (pass|fail)", j["log"], re.M)
            if first:
                rows[(b, "web-typecheck")]["expected_shards"] += 1
                if m:
                    rows[(b, "web-typecheck")]["reported_shards"] += 1
                    if m.group(1) == "pass":
                        rows[(b, "web-typecheck")]["passed"] += 1
                    else:
                        red("web-typecheck", b, "typecheck:web", j["name"])
                else:
                    miss(b, "web-typecheck", j["name"], "shard 1 left no typecheck result")
            vj = find(j, "vitest.json")
            if not j["done"] or not vj:
                miss(b, "web", j["name"], "the job did not finish" if not j["done"] else "no vitest JSON")
                continue
            try:
                d = json.load(open(vj[0]))
            except ValueError:
                miss(b, "web", j["name"], "the vitest JSON doesn't parse (cut short?)")
                continue
            total = int(d.get("numTotalTests") or 0)
            if total == 0:
                miss(b, "web", j["name"], "vitest counted 0 tests")
                continue
            nred = 0
            counted = 0
            for f in d.get("testResults", []):
                fn = web_path(f["name"])
                bad = False
                for a in f.get("assertionResults", []):
                    s = a.get("status")
                    counted += 1
                    name = f"{fn} > {a.get('fullName')}"
                    if s == "passed":
                        rows[(b, "web")]["passed"] += 1
                    elif s == "failed":
                        bad = True
                        nred += 1
                        red("web", b, name, j["name"], "\n".join(a.get("failureMessages") or []))
                    else:
                        rows[(b, "web")]["skipped"] += 1
                    if a.get("duration"):
                        slow.append((a["duration"] / 1000.0, b, "web", name))
                if f.get("status") == "failed" and not bad:
                    nred += 1
                    red("web", b, f"{fn} (whole file)", j["name"], f.get("message") or "")
            if counted != total:
                miss(b, "web", j["name"], f"vitest says {total} tests, its file list holds {counted}")
                continue
            if d.get("success") is not True and nred == 0:
                miss(b, "web", j["name"], "vitest did not succeed and names no failing test (a crashed worker or an unhandled error)")
                continue
            rows[(b, "web")]["reported_shards"] += 1
        elif kind == "cli":
            rows[(b, "cli")]["expected_shards"] += 1
            timing("cli", b, j)
            for m in re.finditer(r"^FR CLI LEFTOUT (\S+) \| (.*)$", j["log"], re.M):
                leftout.add((m.group(1), m.group(2)))
            tsv = find(j, "cli.tsv")
            want = re.search(r"^FR CLI \S+ part \S+: (\d+) of", j["log"], re.M)
            if not tsv or not j["done"] or not want:
                miss(b, "cli", j["name"], "the job did not finish its list" if tsv else "no cli.tsv")
            seen_scripts, nruns = set(), 0
            runs = re.search(r"^FR CLI RUNS (\d+)$", j["log"], re.M)
            for line in open(tsv[0]) if tsv else []:
                c = line.rstrip("\n").split("\t")
                if len(c) < 4:
                    continue
                script, mode, res, secs = c[:4]
                seen_scripts.add(script)
                nruns += 1
                slow.append((float(secs), b, "cli", f"{script} ({mode})"))
                if res == "pass":
                    rows[(b, "cli")]["passed"] += 1
                else:
                    red("cli", b, f"{script} {mode}", j["name"], res)
            if tsv and j["done"] and want:
                if int(want.group(1)) == 0:
                    miss(b, "cli", j["name"], "its share held 0 scripts")
                elif len(seen_scripts) < int(want.group(1)):
                    miss(b, "cli", j["name"], f"{want.group(1)} scripts in its share, {len(seen_scripts)} with a result")
                elif not runs or nruns != int(runs.group(1)):
                    miss(b, "cli", j["name"], f"{runs.group(1) if runs else '?'} runs (script x mode) planned, {nruns} with a result")
                else:
                    rows[(b, "cli")]["reported_shards"] += 1
        elif kind == "gates":
            rows[(b, "gates")]["expected_shards"] += 1
            timing("gates", b, j)
            tsv = find(j, "gates.tsv")
            want = re.search(r"^FR GATES \S+: (\d+) commands", j["log"], re.M)
            if not tsv or not j["done"] or not want:
                miss(b, "gates", j["name"], "the job did not finish its gates")
                continue
            got = 0
            for line in open(tsv[0]):
                c = line.rstrip("\n").split("\t")
                if len(c) < 3:
                    continue
                got += 1
                gname, res = c[0], c[1]
                if res == "pass":
                    rows[(b, "gates")]["passed"] += 1
                elif res == "notrun":
                    leftout.add((f"gate '{gname}' ({j['part']})", f"not run here: {c[4] if len(c) > 4 else ''}"))
                    rows[(b, "gates")]["skipped"] += 1
                else:
                    red("gates", b, f"{gname} ({j['part']})", j["name"], c[4] if len(c) > 4 else "")
            if got != int(want.group(1)) or got == 0:
                miss(b, "gates", j["name"], f"{want.group(1)} gates for the lane, {got} with a result")
            else:
                rows[(b, "gates")]["reported_shards"] += 1
        elif kind == "mac":
            rows[(b, "mac-core")]["expected_shards"] += 1
            timing("mac-core", b, j)
            jf = find(j, "junit-mac.xml")
            cases = junit_cases(jf[0], "mac") if jf else None
            if not j["done"] or cases is None:
                miss(b, "mac-core", j["name"], "the job did not finish" if not j["done"] else "no readable JUnit")
                continue
            expected = set(read_list((find(j, "expected-mac.txt") or [None])[0]))
            if not expected:
                miss(b, "mac-core", j["name"], "no list of the tests (or 0 listed)")
                continue
            got = set()
            for c in cases:
                name = f"{c['binary']} {c['test']}"
                got.add((c["binary"], c["test"]))
                if c["status"] == "passed":
                    rows[(b, "mac-core")]["passed"] += 1
                elif c["status"] == "skipped":
                    rows[(b, "mac-core")]["skipped"] += 1
                else:
                    red("mac-core", b, name, j["name"], c["msg"])
                slow.append((c["secs"], b, "mac-core", name))
            rows[(b, "mac-core")]["missing"] += len(expected - got)
            rows[(b, "mac-core")]["ignored"] += len(read_list((find(j, "ignored-mac.txt") or [None])[0]))
            rows[(b, "mac-core")]["reported_shards"] += 1
            # The extra crates and feature sets the Mac lane ran (feature-sets.tsv).
            for ex in find(j, "expected-mac-*.txt"):
                n = os.path.basename(ex)[len("expected-mac-"):-len(".txt")]
                want = set(read_list(ex))
                rows[(b, "mac-crates")]["expected_shards"] += 1
                if not want:
                    miss(b, "mac-crates", j["name"], f"{n}: 0 tests listed")
                    continue
                jx = find(j, f"junit-mac-{n}.xml")
                cs = junit_cases(jx[0], "mac") if jx else None
                if cs is None:
                    miss(b, "mac-crates", j["name"], f"{n}: no readable JUnit")
                    continue
                got = set()
                for c in cs:
                    got.add((c["binary"], c["test"]))
                    nm = f"{n}: {c['binary']} {c['test']}"
                    if c["status"] == "passed":
                        rows[(b, "mac-crates")]["passed"] += 1
                    elif c["status"] == "skipped":
                        rows[(b, "mac-crates")]["skipped"] += 1
                    else:
                        red("mac-crates", b, nm, j["name"], c["msg"])
                rows[(b, "mac-crates")]["missing"] += len(want - got)
                rows[(b, "mac-crates")]["reported_shards"] += 1
            # The keychain's hygiene is a result too.
            rows[(b, "mac-keychain")]["expected_shards"] += 1
            kc = re.search(r"^FR KEYCHAIN tests run: (\d+)", j["log"], re.M)
            ok = 0
            if not kc or int(kc.group(1)) == 0:
                red("mac-keychain", b, "keychain tests ran", j["name"], "no keychain test ran" if kc else "no keychain count")
            else:
                ok += 1
            if not re.search(r"^FR KEYCHAIN search list unchanged", j["log"], re.M):
                red("mac-keychain", b, "the user's keychain search list is unchanged", j["name"], "it changed, or wasn't checked")
            else:
                ok += 1
            left = re.search(r"^FR KEYCHAIN temporary ones left: (\d+)", j["log"], re.M)
            if not left or int(left.group(1)) != 0:
                red("mac-keychain", b, "no temporary keychain is left", j["name"], f"{left.group(1) if left else 'unknown'} left")
            else:
                ok += 1
            rows[(b, "mac-keychain")]["passed"] += ok
            rows[(b, "mac-keychain")]["reported_shards"] += 1

    # A brand's main archive split into shards that list 0 tests altogether is no test run.
    for b in brands:
        if any(p["kind"] == "shard" and p["brand"] == b for p in planned) and not targeted:
            for a in named[b] | ({"main"} if "main" in named[b] or not named[b] else set()):
                # A single crate's archive may hold no test on Linux; every other must hold some.
                if totals[(b, a)] == 0 and not a.startswith("crate-"):
                    problems.append(f"{b}: the Rust shards listed 0 tests of the {a} archive in all")

    for b in brands:
        if targeted and any(p["kind"] == "shard" and p["brand"] == b for p in planned) and sum(v for (bb, _), v in totals.items() if bb == b) == 0:
            problems.append(f"{b}: the targeted run's filter names no test in any of its builds")

    # Pass 2: the one-process runs, judged against every shard of their brand.
    for j in jobs:
        if j["kind"] != "oneproc":
            continue
        b = j["brand"]
        # The daemon's lib+bins and k2-core: the runs a gate (scripts/test-gate-linux.sh, cargo test)
        # has always made in one process: they gate. The other sets (integration binaries, k5-cli,
        # the other crates) were never run that way before 0.47.8, so they have no baseline: their
        # reds are listed in their own part, which shows but doesn't gate, until a baseline exists.
        op = "one-process" if j["part"] in ("daemon", "core") else "one-process-new"
        if op == "one-process-new" and gates_now:
            op = "one-process-sets"   # gating from the baseline's release on (reds in the baseline count as known)
        rows[(b, op)]["expected_shards"] += 1
        timing(op, b, j)
        wants = {m.group(1): int(m.group(2)) for m in re.finditer(r"^FR ONEPROC-WANT (\S+) \| (\d+)$", j["log"], re.M)}
        if not j["done"] or not wants:
            miss(b, op, j["name"], "the job did not finish" if not j["done"] else "it chose no binary")
        results = {}
        for m in re.finditer(r"^FR ONEPROC (\S+) \| rc=(\d+) secs=\d+ ran=(\d+) \| (.*)$", j["log"], re.M):
            results[m.group(1)] = (int(m.group(2)), int(m.group(3)), m.group(4))
        ok = bool(j["done"] and wants)
        for bid, n in wants.items():
            r = results.get(bid)
            if not r:
                ok = False
                miss(b, op, j["name"], f"{bid}: not run (no result line)")
            elif not r[2].startswith("test result:") or r[0] not in (0, 101):
                ok = False
                miss(b, op, j["name"], f"{bid}: rc={r[0]}, {r[2][:120]}")
            elif r[1] != n:
                ok = False
                miss(b, op, j["name"], f"{bid}: {r[1]} tests ran in one process, nextest lists {n}")
        # Each binary's own rows must be there, as many as nextest lists, and agree with its exit:
        # rc 101 means at least one red row, rc 0 none (a dropped or cut fetch never reads green).
        safe = {re.sub(r"[^A-Za-z0-9_.-]", "_", bid): bid for bid in wants}
        have = {safe.get(os.path.basename(f)[len("oneproc-"):-len(".tsv")]): f for f in find(j, "oneproc-*.tsv")}
        for bid, n in wants.items():
            r = results.get(bid)
            if not r:
                continue
            f = have.get(bid)
            if not f:
                ok = False
                miss(b, op, j["name"], f"{bid}: no result file (oneproc-*.tsv) fetched")
                continue
            sts = [line.rstrip("\n").partition("\t")[2] for line in open(f)]
            okn, red_n = sts.count("ok"), sts.count("FAILED")
            if okn + red_n != n:
                ok = False
                miss(b, op, j["name"], f"{bid}: its result file holds {okn + red_n} results, nextest lists {n}")
            elif (lambda m: m and (int(m.group(1)), int(m.group(2))) != (okn, red_n))(re.search(r"test result: \w+\. (\d+) passed; (\d+) failed", r[2])):
                ok = False
                miss(b, op, j["name"], f"{bid}: its result file says {okn} passed / {red_n} failed, libtest's summary {r[2][:80]}")
            elif (r[0] == 101) != (red_n > 0):
                ok = False
                miss(b, op, j["name"], f"{bid}: exit {r[0]} but {red_n} red rows")
        if ok:
            rows[(b, op)]["reported_shards"] += 1
        alone = {(m.group(1), m.group(2)): f"{m.group(3)} {m.group(4)}"
                 for m in re.finditer(r"^FR ONEPROC-ALONE (\S+) \| (.+?) \| (\w+) (\w+)$", j["log"], re.M)}
        for f in find(j, "oneproc-*.tsv"):
            owner = safe.get(os.path.basename(f)[len("oneproc-"):-len(".tsv")])
            if owner is None:
                continue
            for line in open(f):
                name, _, st = line.rstrip("\n").partition("\t")
                if st == "ok":
                    rows[(b, op)]["passed"] += 1
                elif st == "ignored":
                    rows[(b, op)]["ignored"] += 1
                elif st == "FAILED":
                    key = (owner, name)
                    full = f"{owner} {name}"
                    in_pass, in_fail = key in passed_in_shards[b], key in failed_in_shards[b]
                    where = ("passed in its shard: red only in one process" if in_pass else
                             "red in its shard too (counted there)" if in_fail else
                             "its brand's shards did not run it" if shards_ran[b] else "no shard of its brand ran")
                    oneproc_reds.append(dict(brand=b, binary=owner, test=name, alone=alone.get(key, "? ?"), where=where))
                    if op != "one-process" and (b, owner, name) in op_base:
                        op_base[(b, owner, name)]["seen"] += 1
                        job_reds[j["name"]] += 1
                        rows[(b, op)]["known"] += 1   # red in the recorded baseline too
                        continue
                    if in_fail and not match_known(known, op, b, full):
                        job_reds[j["name"]] += 1
                        rows[(b, op)]["known"] += 1   # the shard's red already counts it
                        continue
                    red(op, b, full, j["name"], "", where + f"; alone: {alone.get(key, '? ?')}")

    # A job that ran a red test must not have exited 0: its script would hide reds
    # from K5's own view (the counter reads results, never exits, but checks them).
    # And a job that exited non-zero must have counted a red (or be a retry with a red retry): an exit
    # with nothing to show for it is a failure the counter can't see (a crash after its results, a
    # teardown, a kill), never green. A job with no readable record counts as missing.
    retry_red = {j["name"] for j in jobs if j["kind"] == "retry" and any(
        "\tpass\tpass" not in l for f in find(j, "retry.tsv") for l in open(f) if l.strip())}
    for j in jobs:
        if not j["get_ok"]:
            miss(j["brand"], j["kind"], j["name"], "no readable job record (get.json): its exit and state are unknown")
            continue
        ex = j["get"].get("exit")
        if job_reds.get(j["name"]) and ex == 0:
            problems.append(f"{j['name']} exited 0 with {job_reds[j['name']]} red result(s): a job with reds must exit non-zero")
        if ex not in (0, None) and not job_reds.get(j["name"]) and j["name"] not in retry_red:
            problems.append(f"{j['name']} exited {ex} with no red result counted: a failure the counter can't see")
        if ex is None and j["kind"] != "build" and j["get"].get("state") != "done":
            miss(j["brand"], j["kind"], j["name"], f"the job ended {j['get'].get('state')} with no exit")

    # Retries: the labels for the reds.
    retries = {}
    for j in jobs:
        if j["kind"] != "retry":
            continue
        for f in find(j, "retry.tsv"):
            for line in open(f):
                a, bid, name, r1, r2 = (line.rstrip("\n").split("\t") + [""] * 5)[:5]
                lab = ("red alone (real)" if (r1, r2) == ("fail", "fail") else
                       "green alone twice (not reproduced alone: interference, load or the node)" if (r1, r2) == ("pass", "pass") else
                       "the retry found no such test" if "none" in (r1, r2) else "flaky (one pass, one fail alone)")
                retries[(j["brand"], f"{bid} {name}")] = lab
    for r in reds:
        r["retry"] = retries.get((r["brand"], r["name"]), "")

    # Waits that aren't in a job's own queueSecs: time a job waited here for a slot on its node
    # (holds.tsv: name, node, seconds), and time in a node's queue before it was moved (moved.tsv:
    # id, name, seconds).
    held, before_move = {}, {}
    hp, mp = os.path.join(run, "holds.tsv"), os.path.join(run, "moved.tsv")
    for path, into, col in ((hp, held, 2), (mp, before_move, 2)):
        if os.path.exists(path):
            for l in open(path):
                f = l.rstrip("\n").split("\t")
                if len(f) > col and f[col].isdigit():
                    nm = f[0] if into is held else f[1]
                    into[nm] = into.get(nm, 0) + int(f[col])
    phases = {}
    for kind in ("build", "shard", "oneproc", "retry", "cli", "web", "mac", "gates"):
        js = [j for j in jobs if j["kind"] == kind]
        if not js:
            continue
        s0 = [j["submitted"] for j in js if j["submitted"]]
        st = [j["get"].get("startedAt") for j in js if j["get"].get("startedAt")]
        e = [j["get"].get("endedAt") for j in js if j["get"].get("endedAt")]
        phases[kind] = dict(jobs=len(js), first_submit=min(s0) if s0 else None, first_start=min(st) if st else None,
                            last_end=max(e) if e else None, busy=sum(int(j["get"].get("durationSecs") or 0) for j in js),
                            queued=sum(int(j["get"].get("queueSecs") or 0) for j in js), unfinished=sum(1 for j in js if not j["get"].get("endedAt")),
                            held=sum(held.get(j["name"], 0) for j in js), queued_moved=sum(before_move.get(j["name"], 0) for j in js),
                            queued_max=max([int(j["get"].get("queueSecs") or 0) for j in js] or [0]))
    base_gone = {b: sorted(set(web_base[b][0]) - web_base_hit[b]) for b in brands if web_base.get(b, (None,))[0] is not None}
    op_unseen = [r for r in op_base.values() if not r["seen"]]
    return dict(jobs=jobs, brands=brands, rows=rows, reds=reds, slow=slow, missing=missing, problems=problems, info=info, op_unseen=op_unseen,
                leftout=sorted(leftout), oneproc_reds=oneproc_reds, times=times, known=known, expired=expired,
                phases=phases, web_base={b: v[1] for b, v in web_base.items() if v[0] is not None}, base_gone=base_gone, meta=meta)


def verdict(c):
    """(green?, table rows)."""
    ok = not c["missing"] and not c["problems"]
    table = []
    for b in c["brands"]:
        for p in PART_ORDER:
            if (b, p) not in c["rows"]:
                continue
            r = c["rows"][(b, p)]
            status = "PASS"
            if r["reported_shards"] < r["expected_shards"] or r["missing"]:
                status = "FAIL (missing)"
            elif r["failed"]:
                status = "FAIL"
            elif r["passed"] == 0 and r["known"] == 0:
                # Nothing of this part ran. Only gates may be left out that way, and only when each one
                # said why ("not run here", a crate the commit lacks); any other part that ran nothing is RED.
                if p == "gates" and r["skipped"] > 0:
                    status = "LEFT OUT (nothing ran)"
                else:
                    status = "FAIL (nothing ran)"
            if p in INFO_PARTS and status != "PASS":
                status = "INFO: " + status   # listed, not gating (see the part's note)
            ok = ok and (status == "PASS" or status.startswith("LEFT OUT") or p in INFO_PARTS)
            tm = c["times"].get((b, p))
            table.append(dict(brand=b, part=p, status=status, **r,
                              wall=(tm["last"] - tm["first"]) if tm and tm["first"] and tm["last"] else None,
                              busy=tm["busy"] if tm else 0, nodes=sorted(tm["nodes"]) if tm else []))
    return ok and bool(table), table


def report(run):
    t0 = time.time()
    c = collect(run)
    meta = c["meta"]
    green, table = verdict(c)
    ends = [j["get"].get("endedAt") for j in c["jobs"] if j["get"].get("endedAt")]
    start = meta.get("started")
    wall = (max(ends) - start) if (ends and start) else None
    left = len(c["leftout"]) + len(meta.get("leftOut", [])) + sum(1 for t in table if t["status"].startswith("LEFT OUT"))
    out = [f"# Final run {meta.get('sha', '')[:10]} ({meta.get('version', '?')}, {meta.get('mode', 'full')})\n",
           f"Started {meta.get('startedIso', '?')}; wall clock {fmt_secs(wall) if wall else '?'}; {len(c['jobs'])} jobs sent of {len(meta.get('planned', []))} planned.\n",
           "Counts are read from JUnit, vitest JSON and tests/cli result rows, never from exit codes. `failed` = red and not on "
           "known-reds.tsv (web: not red on the base run for the same first error line); `known` = on it.\n",
           "| brand | part | passed | failed (new) | known | skipped | ignored | missing tests | shards | status | wall | job time | nodes |",
           "|---|---|--:|--:|--:|--:|--:|--:|--:|---|--:|--:|--:|"]
    for t in table:
        out.append(f"| {t['brand']} | {t['part']} | {t['passed']} | {t['failed']} | {t['known']} | {t['skipped']} | {t['ignored']} | {t['missing']} | "
                   f"{t['reported_shards']}/{t['expected_shards']} | {t['status']} | {fmt_secs(t['wall']) if t['wall'] else '-'} | {fmt_secs(t['busy'])} | {len(t['nodes'])} |")
    whole = f" — and {left} parts or suites were LEFT OUT (listed below): not a complete final run" if left else ""
    out.append(f"\n**Verdict: {'GREEN for what ran (every planned job counted, no new red)' if green else 'RED'}{whole}**\n")
    if c["problems"]:
        out.append("## Problems that make the run RED\n")
        out += [f"- {p}" for p in c["problems"]]
    if c["missing"]:
        out.append("\n## Missing results (each one is RED)\n")
        out += [f"- {m['brand']} {m['part']}: {m['job']}: {m['why']}" for m in c["missing"]]
    st = meta.get("started") or 0
    out.append("\n## Wall clock per phase\n")
    out.append("From the run's start; wall = first submit to last end of that kind of job; job time = the jobs' run time added up; "
               "queued = their waits in the nodes' queues added up (longest one in brackets); held = waits here for a slot on their build's node "
               "(this server's share there); queued, then moved = waits in a node's queue before the job was taken back and sent to a spare build.\n")
    out.append("| phase | jobs | first start | last end | wall | job time | queued | held | queued, then moved | unfinished |\n|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|")
    for k, ph in c["phases"].items():
        a = ph["first_submit"] or 0
        out.append(f"| {k} | {ph['jobs']} | {fmt_secs((ph['first_start'] or st) - st)} | {fmt_secs(ph['last_end'] - st) if ph['last_end'] else '-'} | "
                   f"{fmt_secs(ph['last_end'] - a) if ph['last_end'] and a else '-'} | {fmt_secs(ph['busy'])} | {fmt_secs(ph['queued'])} ({fmt_secs(ph.get('queued_max'))}) | "
                   f"{fmt_secs(ph.get('held'))} | {fmt_secs(ph.get('queued_moved'))} | {ph['unfinished']} |")
    out.append("| counting | - | - | - | COUNTING_SECS | - | - | - | - | - |")
    new = [r for r in c["reds"] if not r["known"] and r["part"] not in INFO_PARTS]
    out.append(f"\n## New reds ({len(new)})\n")
    for r in sorted(new, key=lambda r: (r["brand"], r["part"], r["name"])):
        bits = [x for x in (r["retry"], r["note"]) if x]
        out.append(f"- {r['brand']} {r['part']}: `{r['name']}`{' — ' + '; '.join(bits) if bits else ''} ({r['job']}) {norm_msg(r['msg'])[:160]}")
    nb = [r for r in c["reds"] if not r["known"] and r["part"] in INFO_PARTS]
    if nb or c["info"]:
        out.append(f"\n## One process, no baseline yet ({len(nb)} red, {len(c['info'])} results missing): shown, not gating\n")
        out.append("Integration binaries, k5-cli and the other crates were never run with all their tests in one process before 0.47.8; "
                   "these runs show what breaks when they share one, until a baseline is agreed.\n")
        out += [f"- {r['brand']} `{r['name'][:160]}` — {r['note']}" for r in nb[:200]]
        if len(nb) > 200:
            out.append(f"- … and {len(nb) - 200} more (report.json)")
        out += [f"- {m['brand']} {m['job']}: {m['why']}" for m in c["info"]]
    kn = [r for r in c["reds"] if r["known"]]
    out.append(f"\n## Known reds seen ({len(kn)})\n")
    agg = defaultdict(int)
    for r in kn:
        agg[(r["brand"], r["part"], r["reason"], r["fix"])] += 1
    for (b, p, why, fix), n in sorted(agg.items()):
        out.append(f"- {b} {p}: {n} × {why} (fix: {fix})")
    for b, base in c["web_base"].items():
        gone = c["base_gone"].get(b, [])
        out.append(f"\n## Web {b}: compared with the base {base}\n")
        out.append(f"New = red now and not red on the base (or red there for another reason). Red on the base, not red now: {len(gone)} (fixed, renamed, or not run)."
                   + "".join(f"\n- `{n[:200]}`" for n in gone[:30]) + (f"\n- … and {len(gone) - 30} more (report.json)" if len(gone) > 30 else ""))
    for b in c["brands"]:
        if (b, "web") in c["rows"] and b not in c["web_base"]:
            out.append(f"\nWeb {b}: no base given (--web-base {b}=FILE): every web red counts as new.")
    if c["op_unseen"]:
        out.append(f"\n## oneproc-baseline.tsv rows not red this run ({len(c['op_unseen'])}): fixed, or not run here\n")
        out += [f"- line {r['line']} {r['brand']} `{r['bid']} {r['test']}` (gone by {r['expiry']})" for r in c["op_unseen"]]
    unseen = [k for k in c["known"] if not k["seen"]]
    if unseen:
        out.append(f"\n## Known-red rows not red this run ({len(unseen)}): fixed, or not run here\n")
        out += [f"- row {k['row']} {k['brand']} {k['part']}: `{k['name']}` ({k['fix']}; gone by {k['expiry']})" for k in unseen]
    out.append(f"\n## Reds of the one-process runs ({len(c['oneproc_reds'])})\n")
    out.append("Each binary ran once with all its tests in one process (as cargo test runs it); each red test then ran alone twice.\n")
    for r in c["oneproc_reds"]:
        out.append(f"- {r['brand']} `{r['binary']}` `{r['test']}`: {r['where']}; alone: {r['alone']}")
    out.append("\n## Left out\n")
    out += [f"- tests/cli/{n}: {w}" if w.startswith("a help-page") else f"- {n} {w}" for n, w in c["leftout"]]
    out += [f"- {n}" for n in meta.get("leftOut", [])]
    out.append("\n## Slowest 20 tests\n\n| secs | brand | part | test |\n|--:|---|---|---|")
    for s, b, p, name in sorted(c["slow"], reverse=True)[:20]:
        out.append(f"| {s:.1f} | {b} | {p} | `{name[:150]}` |")
    out.append("\n## Jobs\n\n| job | id | node | state | exit | queued | ran |\n|---|---|---|---|--:|--:|--:|")
    for j in c["jobs"]:
        g = j["get"]
        out.append(f"| {j['name']} | {j['id']} | {g.get('node', '')} | {g.get('state', 'unfinished')} | {g.get('exit', '')} | {fmt_secs(g.get('queueSecs'))} | {fmt_secs(g.get('durationSecs'))} |")
    counting = time.time() - t0
    out = [l.replace("COUNTING_SECS", f"{counting:.1f}s") for l in out]
    open(os.path.join(run, "report.md"), "w").write("\n".join(out) + "\n")
    js = dict(sha=meta.get("sha"), version=meta.get("version"), mode=meta.get("mode", "full"), verdict="green" if green else "red",
              wallSecs=wall, countingSecs=round(counting, 1), phases=c["phases"], table=table, problems=c["problems"], missing=c["missing"],
              reds=c["reds"], oneProcessReds=c["oneproc_reds"], webBase=c["web_base"], webBaseNoLongerRed=c["base_gone"],
              knownNotSeen=[dict(row=k["row"], part=k["part"], brand=k["brand"], name=k["name"]) for k in unseen],
              leftOut=[f"tests/cli/{n}: {w}" if w.startswith("a help-page") else f"{n} {w}" for n, w in c["leftout"]] + meta.get("leftOut", []),
              slowest=[dict(secs=s, brand=b, part=p, test=n) for s, b, p, n in sorted(c["slow"], reverse=True)[:20]],
              jobs=[dict(name=j["name"], id=j["id"], kind=j["kind"], brand=j["brand"], node=j["get"].get("node"), state=j["get"].get("state"),
                         exit=j["get"].get("exit"), queueSecs=j["get"].get("queueSecs"), durationSecs=j["get"].get("durationSecs")) for j in c["jobs"]])
    json.dump(js, open(os.path.join(run, "report.json"), "w"), indent=1, default=list)
    print("\n".join(out[:6 + len(table) + 2]))
    return 0 if green else 1


def failed(run, brand):
    """The brand's new (not known) red Rust tests, for the retry jobs: "<group>\t<archive>\t<binary>\t<test>"
    (the group is the build the red test's shard ran on)."""
    c = collect(run)
    group = {j["name"]: j["slot"] for j in c["jobs"]}
    seen = set()
    for r in c["reds"]:
        if r["brand"] != brand or r["part"] not in RUST_PARTS or r["known"]:
            continue
        bid, _, test = r["name"].partition(" ")
        test = re.sub(r" \[feat-[^\]]+\]$", "", test)
        a = r.get("archive") or ""
        if not a:
            raise SystemExit(f"count.py failed: the red {r['name']} has no archive")
        g = group.get(r["job"], "")
        if (g, a, bid, test) not in seen:
            seen.add((g, a, bid, test))
            print(f"{g}\t{a}\t{bid}\t{test}")


# ---------------------------------------------------------------- self test
def selftest():
    """Builds small runs on disk, one per way a part can fail or go unrun, and checks each is RED;
    and one healthy run that must be GREEN (so the reds aren't red for some other reason)."""
    junit = lambda cases: ('<?xml version="1.0"?><testsuites>' + "".join(
        f'<testsuite name="{b}"><testcase name="{t}" time="0.1">{'<failure message="boom"/>' if s == "fail" else ""}</testcase></testsuite>'
        for b, t, s in cases) + "</testsuites>")
    known_rows = ("daemon-unit\t*\tk2-daemon a::known\ta known red\titem 1\t0.47.9\n")

    def mk(jobs, planned=None, version="0.47.8-rc.1", known=known_rows, base=None, mode="full", moved=(), oneproc_base="# gates-from 0.48.0\n"):
        d = tempfile.mkdtemp(prefix="fr-selftest-")
        if planned is None:
            planned = [dict(name=n, kind=j["kind"], brand=j.get("brand", "k5"), part=j.get("part", "1/1")) for n, j in jobs.items() if not j.get("name_as")]
        json.dump(dict(sha="0" * 40, started=1000, version=version, planned=planned, leftOut=[], mode=mode), open(os.path.join(d, "run.json"), "w"))
        open(os.path.join(d, "known-reds.tsv"), "w").write(known)
        if base:
            json.dump(base, open(os.path.join(d, "web-base-k5.json"), "w"))
        open(os.path.join(d, "oneproc-baseline.tsv"), "w").write(oneproc_base)
        if moved:
            open(os.path.join(d, "moved.tsv"), "w").write("".join(f"id{n}\t{n}\n" for n in moved))
        with open(os.path.join(d, "jobs.tsv"), "w") as f:
            for n, j in jobs.items():
                if j.get("name_as"):   # the same job name sent again (a moved job's successor)
                    f.write(f"{j['name_as']}\tidnew{n}\t{j['kind']}\t{j.get('brand', 'k5')}\t{j.get('part', '1/1')}\t1\t1000\n")
                    jd = os.path.join(d, "jobs", j["name_as"], "files", "fr-out")
                    os.makedirs(jd, exist_ok=True)
                    json.dump(dict(node="node-b", state="done", exit=0, durationSecs=10, queueSecs=1, startedAt=1001, endedAt=1011), open(os.path.join(d, "jobs", j["name_as"], "get.json"), "w"))
                    open(os.path.join(d, "jobs", j["name_as"], "log.txt"), "w").write(j.get("log", "") + "\nFR JOB DONE x after 1s\n")
                    for fn, body in j.get("files", {}).items():
                        open(os.path.join(jd, fn), "w").write(body)
                    continue
                f.write(f"{n}\tid{n}\t{j['kind']}\t{j.get('brand', 'k5')}\t{j.get('part', '1/1')}\t{j.get('slot', '1')}\t1000\n")
                jd = os.path.join(d, "jobs", n, "files", "fr-out")
                os.makedirs(jd)
                if "get" in j:
                    open(os.path.join(d, "jobs", n, "get.json"), "w").write(j["get"])
                else:
                    json.dump(dict(node="node-a", state="done", exit=j.get("exit", 0), durationSecs=10, queueSecs=1, startedAt=1001, endedAt=1011),
                              open(os.path.join(d, "jobs", n, "get.json"), "w"))
                if "fetch_rc" in j:
                    open(os.path.join(d, "jobs", n, "fetch.rc"), "w").write(str(j["fetch_rc"]))
                open(os.path.join(d, "jobs", n, "log.txt"), "w").write(j.get("log", "") + ("\nFR JOB DONE x after 1s\n" if j.get("done", True) else ""))
                for fn, body in j.get("files", {}).items():
                    open(os.path.join(jd, fn), "w").write(body)
        return d

    def shard(cases=(("k2-daemon", "a::ok", "pass"),), expected=None, log="FR ARCHIVES main\n", **kw):
        kw = {k: v for k, v in kw.items()}
        exp = expected if expected is not None else "".join(f"{b} {t}\n" for b, t, _ in cases)
        return dict(kind="shard", log=log, files={"expected-main.txt": exp, "junit-main.xml": junit(cases),
                                         "expected-features.txt": "", "ignored-main.txt": "", "ignored-features.txt": ""}, **kw)

    def web(results, total=None, success=True, part="2/2", log="", **kw):
        n = sum(len(r[1]) for r in results)
        d = dict(numTotalTests=n if total is None else total, success=success,
                 testResults=[dict(name="/work/src/" + f, status="failed" if any(s == "failed" for _, s, _ in a) else "passed",
                                   assertionResults=[dict(fullName=t, status=s, failureMessages=[m] if m else []) for t, s, m in a]) for f, a in results])
        return dict(kind="web", part=part, log=log, files={"vitest.json": json.dumps(d)}, **kw)

    def oneproc(wants, results, tsv, **kw):
        log = "".join(f"FR ONEPROC-WANT {b} | {n}\n" for b, n in wants.items()) + "".join(
            f"FR ONEPROC {b} | rc={rc} secs=1 ran={ran} | {res}\n" for b, (rc, ran, res) in results.items())
        kw.setdefault("part", "daemon")
        return dict(kind="oneproc", log=log, files={f"oneproc-{re.sub(r'[^A-Za-z0-9_.-]', '_', b)}.tsv": body for b, body in tsv.items()}, **kw)

    mac_log = "FR KEYCHAIN tests run: 20, failed: 0\nFR KEYCHAIN search list unchanged\nFR KEYCHAIN temporary ones left: 0\n"

    def mac(log=mac_log, expected="k2-core a::ok\n", cases=(("k2-core", "a::ok", "pass"),), **kw):
        return dict(kind="mac", log=log, files={"expected-mac.txt": expected, "junit-mac.xml": junit(cases), "ignored-mac.txt": ""}, **kw)

    ok_web = web([("src/a.test.ts", [("t1", "passed", "")])])
    cases = {
        "healthy run (must be GREEN)": (dict(s1=shard(), w1=ok_web, m1=mac(),
                                             o1=oneproc({"k2-daemon": 1}, {"k2-daemon": (0, 1, "test result: ok. 1 passed")}, {"k2-daemon": "a::ok\tok\n"})), {}, True),
        "one-process red, no shard ran": (dict(o1=oneproc({"k2-daemon": 1}, {"k2-daemon": (101, 1, "test result: FAILED. 0 passed; 1 failed")}, {"k2-daemon": "a::x\tFAILED\n"})), {}, False),
        "one-process red before its shard in jobs.tsv": (dict(o1=oneproc({"k2-daemon": 1}, {"k2-daemon": (101, 1, "test result: FAILED. 0 passed; 1 failed")}, {"k2-daemon": "a::ok\tFAILED\n"}), s1=shard()), {}, False),
        "one-process binary with no result line": (dict(s1=shard(), o1=oneproc({"k2-daemon": 1}, {"k2-daemon": (124, 0, "no result line (killed at the limit, or crashed)")}, {"k2-daemon": ""})), {}, False),
        "one-process binary missing": (dict(s1=shard(), o1=oneproc({"k2-daemon": 1, "k2-core": 5}, {"k2-daemon": (0, 1, "test result: ok. 1 passed")}, {"k2-daemon": "a::ok\tok\n"})), {}, False),
        "one-process ran fewer than listed": (dict(s1=shard(), o1=oneproc({"k2-daemon": 3}, {"k2-daemon": (0, 1, "test result: ok. 1 passed")}, {"k2-daemon": "a::ok\tok\n"})), {}, False),
        "one-process job not finished": (dict(s1=shard(), o1=oneproc({"k2-daemon": 1}, {}, {}, done=False)), {}, False),
        "web job not finished": (dict(w1=web([("src/a.test.ts", [("t1", "passed", "")])], done=False)), {}, False),
        "web JSON cut short": (dict(w1=dict(kind="web", part="2/2", files={"vitest.json": '{"numTotalTests": 3, "testRes'})), {}, False),
        "web 0 tests": (dict(w1=web([], total=0)), {}, False),
        "web failed with no failing test": (dict(w1=web([("src/a.test.ts", [("t1", "passed", "")])], success=False)), {}, False),
        "web total above its file list": (dict(w1=web([("src/a.test.ts", [("t1", "passed", "")])], total=5)), {}, False),
        "web shard 1 without typecheck": (dict(w1=web([("src/a.test.ts", [("t1", "passed", "")])], part="1/2")), {}, False),
        "web red on the base for another reason": (dict(w1=web([("src/a.test.ts", [("t1", "failed", "Error: new reason")])], success=False)),
                                                        dict(base=dict(commit="b" * 10, version="0.47.6", failed=[["src/a.test.ts", "t1", "Error: old reason"]])), False),
        "mac not finished": (dict(m1=mac(done=False)), {}, False),
        "mac fewer tests than listed": (dict(m1=mac(expected="k2-core a::ok\nk2-core a::two\n")), {}, False),
        "mac keychain list changed": (dict(m1=mac(log=mac_log.replace("search list unchanged", "SEARCH LIST CHANGED"))), {}, False),
        "mac keychain tests 0": (dict(m1=mac(log=mac_log.replace("run: 20", "run: 0"))), {}, False),
        "a gate that failed": (dict(g1=dict(kind="gates", part="linux", exit=1, log="FR GATES linux: 1 commands\n", files={"gates.tsv": "kessel-term clippy\tfail\t3\t101\texit 101\n"})), {}, False),
        "gates short of the lane's list": (dict(g1=dict(kind="gates", part="linux", log="FR GATES linux: 2 commands\n", files={"gates.tsv": "kessel-term clippy\tpass\t3\t0\t\n"})), {}, False),
        "a red in a one-process run with no baseline (must be GREEN, listed)": (dict(s1=shard(), o1=oneproc({"k2-daemon::it_x": 1}, {"k2-daemon::it_x": (101, 1, "test result: FAILED. 0 passed; 1 failed")}, {"k2-daemon::it_x": "a::ok\tFAILED\n"}, exit=1, part="it")), {}, True),
        "a red in the daemon's one-process run (gating)": (dict(s1=shard(), o1=oneproc({"k2-daemon": 1}, {"k2-daemon": (101, 1, "test result: FAILED. 0 passed; 1 failed")}, {"k2-daemon": "a::ok\tFAILED\n"}, exit=1, part="daemon")), {}, False),
        "a no-baseline one-process red not in the baseline, once it gates": (dict(s1=shard(), o1=oneproc({"k2-daemon::it_x": 1}, {"k2-daemon::it_x": (101, 1, "test result: FAILED. 0 passed; 1 failed")}, {"k2-daemon::it_x": "a::ok\tFAILED\n"}, exit=1, part="it")),
            dict(version="0.47.8-rc.1", oneproc_base="# gates-from 0.47.8\nk5\tk2-daemon::it_x\ta::other\tshares a port in one process\t0.48.0\n"), False),
        "a no-baseline one-process red in the baseline, once it gates (must be GREEN)": (dict(s1=shard(), o1=oneproc({"k2-daemon::it_x": 1}, {"k2-daemon::it_x": (101, 1, "test result: FAILED. 0 passed; 1 failed")}, {"k2-daemon::it_x": "a::ok\tFAILED\n"}, exit=1, part="it")),
            dict(version="0.47.8-rc.1", oneproc_base="# gates-from 0.47.8\nk5\tk2-daemon::it_x\ta::ok\tshares a port in one process\t0.48.0\n"), True),
        "a job that exited non-zero with no red counted": (dict(s1=shard(exit=101)), {}, False),
        "a job whose record (get.json) is missing or unreadable": (dict(s1=shard(get="{not json")), {}, False),
        "oneproc-baseline.tsv with a mistyped header": (dict(s1=shard()), dict(oneproc_base="# gates-fron 0.47.8\n"), False),
        "oneproc-baseline.tsv row without reason and expiry": (dict(s1=shard()), dict(oneproc_base="# gates-from 0.48.0\nk5\tk2-daemon::it_x\ta::ok\n"), False),
        "an expired oneproc-baseline.tsv row": (dict(s1=shard()), dict(version="0.48.1", known="", oneproc_base="# gates-from 0.48.0\nk5\tk2-daemon::it_x\ta::ok\tr\t0.48.1\n"), False),
        "the daemon's one-process reds are never taken from the baseline": (dict(s1=shard(), o1=oneproc({"k2-daemon": 1}, {"k2-daemon": (101, 1, "test result: FAILED. 0 passed; 1 failed")}, {"k2-daemon": "a::ok\tFAILED\n"}, exit=1, part="daemon")),
            dict(oneproc_base="# gates-from 0.47.8\nk5\tk2-daemon\ta::ok\tr\t0.48.0\n"), False),
        "a one-process result file that disagrees with libtest's summary": (dict(s1=shard(), o1=oneproc({"k2-daemon": 2}, {"k2-daemon": (101, 2, "test result: FAILED. 0 passed; 2 failed")}, {"k2-daemon": "a::ok\tok\na::b\tFAILED\n"}, exit=1)), {}, False),
        "a Mac feature set that lists 0 tests": (dict(m1=dict(mac(), files=dict(mac()["files"], **{"expected-mac-kessel-term-x.txt": "", "junit-mac-kessel-term-x.xml": junit(())}))), {}, False),
        "a moved job with a live successor (must be GREEN)": (dict(s1=shard(), s1b=dict(shard(), name_as="s1")), dict(moved=("s1",)), True),
        "count.py failed names a core red's own archive": ("FAILED-ARCHIVE", {}, True),
        "gates that all said not run here are left out, never a pass": ("GATES-LEFTOUT", {}, True),
        "a part other than gates where nothing ran is RED (a web shard whose tests were all skipped)": (dict(w1=web([("src/a.test.ts", [("t1", "skipped", ""), ("t2", "skipped", "")])])), {}, False),
        "a gates job that ran nothing and gave no reason is RED": (dict(g1=dict(kind="gates", part="linux", log="FR GATES linux: 0 commands\n", files={"gates.tsv": ""})), {}, False),
        "a Mac feature set with no JUnit": (dict(m1=dict(mac(), files=dict(mac()["files"], **{"expected-mac-kessel-term-local.txt": "kessel-term a::t\n"}))), {}, False),
        "mac keychain leftovers": (dict(m1=mac(log=mac_log.replace("left: 0", "left: 2"))), {}, False),
        "nothing planned": (dict(), dict(planned=[]), False),
        "planned job never sent": (dict(s1=shard()), dict(planned=[dict(name="s1", kind="shard", brand="k5", part="1/2"), dict(name="s2", kind="shard", brand="k5", part="2/2")]), False),
        "shard listing 0 tests": (dict(s1=shard(cases=(), expected="")), {}, False),
        "shard junit short of its list": (dict(s1=shard(expected="k2-daemon a::ok\nk2-daemon a::gone\n")), {}, False),
        "shard not finished": (dict(s1=shard(done=False)), {}, False),
        "a cli share whose runs fall short of its scripts x modes": (dict(c1=dict(kind="cli", log="FR CLI k2 part 1/1: 1 of 1 scripts\nFR CLI RUNS 2\n", files={"cli.tsv": "a.sh\tbash\tpass\t1\t0\n"})), {}, False),
        "cli job not finished its list": (dict(c1=dict(kind="cli", log="FR CLI k5 part 1/1: 2 of 2 scripts\n", files={"cli.tsv": "a.sh\tbinary\tpass\t1\t0\n"})), {}, False),
        "rc version expires an X.Y.Z row": (dict(s1=shard(cases=(("k2-daemon", "a::known", "fail"),))), dict(version="0.47.9-rc.1"), False),
        "an expired row fails even when not red": (dict(s1=shard()), dict(version="0.47.9"), False),
        "unanchored re: row refused": (dict(s1=shard()), dict(known=known_rows + "cli\t*\tre:.*\tx\ty\t0.48.0\n"), False),
        "re: row on a Rust part refused": (dict(s1=shard()), dict(known=known_rows + "core\tk5\tre:^a[.]sh x\tx\ty\t0.48.0\n"), False),
        "row with no expiry refused": (dict(s1=shard()), dict(known=known_rows + "core\tk5\tk2-core a::b\tx\ty\n"), False),
        "why: column must match the failure": (dict(s1=shard(cases=(("k2-daemon", "a::known", "fail"),))),
                                                    dict(known="daemon-unit\t*\tk2-daemon a::known\tr\tf\t0.47.9\twhy:^something else\n"), False),
        "no version": (dict(s1=shard()), dict(version=""), False),
        "a new red": (dict(s1=shard(cases=(("k2-daemon", "a::new", "fail"),))), {}, False),
        "targeted filter that names no test": (dict(s1=shard(cases=(), expected="", log="FR ARCHIVES main\nFR SUMMARY main none: no test\n")), dict(mode="targeted"), False),
        "one-process rc 101 with no result file": (dict(s1=shard(), o1=oneproc({"k2-daemon": 1}, {"k2-daemon": (101, 1, "test result: FAILED. 0 passed; 1 failed")}, {})), {}, False),
        "one-process result file cut short": (dict(s1=shard(), o1=oneproc({"k2-daemon": 3}, {"k2-daemon": (0, 3, "test result: ok. 3 passed")}, {"k2-daemon": "a::ok\tok\n"})), {}, False),
        "one-process rc 101 with no red row": (dict(s1=shard(), o1=oneproc({"k2-daemon": 1}, {"k2-daemon": (101, 1, "test result: FAILED. 0 passed; 1 failed")}, {"k2-daemon": "a::ok\tok\n"})), {}, False),
        "a job whose fetch failed": (dict(s1=shard(fetch_rc=1)), {}, False),
        "cli share of 0 scripts": (dict(c1=dict(kind="cli", log="FR CLI k5 part 9/9: 0 of 2 scripts\n", files={"cli.tsv": ""})), {}, False),
        "targeted 2 brands, one names no test": (dict(s1=shard(log="FR ARCHIVES main\n"),
                                                           s2=dict(shard(cases=(), expected="", log="FR ARCHIVES main\nFR SUMMARY main none: no test\n"), brand="k2")), dict(mode="targeted"), False),
        "a malformed 7th column": (dict(s1=shard()), dict(known=known_rows.rstrip("\n") + "\twh:x\n"), False),
        "re: with a bare alternation": (dict(s1=shard()), dict(known=known_rows + "cli\t*\tre:^a[.]sh |.*\tx\ty\t0.48.0\n"), False),
        "web red on the base whose message the base cut at 6000 characters (must be GREEN)": (
            dict(w1=web([("src/a.test.ts", [("t1", "failed", "Error: " + "x" * 7000)])], success=False, exit=1)),
            dict(base=dict(commit="b" * 10, version="0.47.6", failed=[["src/a.test.ts", "t1", ("Error: " + "x" * 7000)[:6000]]])), True),
        "web red on the base whose message shows another relative age (must be GREEN)": (
            dict(w1=web([("src/a.test.ts", [("t1", "failed", "AssertionError: expected 'Test69d agoship' to contain 'x'")])], success=False, exit=1)),
            dict(base=dict(commit="b" * 10, version="0.47.6", failed=[["src/a.test.ts", "t1", "AssertionError: expected 'Test12d agoship' to contain 'x'"]])), True),
        "a pinned job moved and never sent again": (dict(s1=shard()), dict(moved=("s1",)), False),
        "shard that names no archive": (dict(s1=shard(log="")), {}, False),
        "features archive named but no list": (dict(s1=shard(log="FR ARCHIVES main features\n")), {}, False),
        "a known red, row live (must be GREEN)": (dict(s1=shard(cases=(("k2-daemon", "a::known", "fail"),), exit=100)), {}, True),
        "a shard with a red test whose job exited 0": (dict(s1=shard(cases=(("k2-daemon", "a::known", "fail"),))), {}, False),
        "web red on the base, same reason (must be GREEN)": (dict(w1=web([("src/a.test.ts", [("t1", "failed", "Error: old reason at /work/src/x.ts:3:4")])], success=False, exit=1)),
                                                             dict(base=dict(commit="b" * 10, version="0.47.6", failed=[["src/a.test.ts", "t1", "Error: old reason at /Users/x/y.ts:9:9"]])), True),
        "one-process red also red in its shard (counted once)": (dict(s1=shard(cases=(("k2-daemon", "a::known", "fail"),), exit=100),
                                                                     o1=oneproc({"k2-daemon": 1}, {"k2-daemon": (101, 1, "test result: FAILED. 0 passed; 1 failed")}, {"k2-daemon": "a::known\tFAILED\n"}, exit=1)), {}, True),
    }
    bad = 0
    for title, (jobs, opts, want_green) in cases.items():
        archive_case = jobs == "FAILED-ARCHIVE"
        if jobs == "GATES-LEFTOUT":
            jobs = dict(g1=dict(kind="gates", part="linux", log="FR GATES linux: 2 commands\n",
                                files={"gates.tsv": "kessel-term a\tnotrun\t0\t-\tno crate\nkessel-term b\tnotrun\t0\t-\tno crate\n"}))
        if jobs == "FAILED-ARCHIVE":
            # failed() must name the archive the red's shard ran (here core), never a fixed one.
            jobs = dict(s1=dict(kind="shard", exit=100, slot="core", log="FR ARCHIVES core\n",
                                files={"expected-core.txt": "k2-core a::red\n", "junit-core.xml": junit((("k2-core", "a::red", "fail"),)), "ignored-core.txt": ""}))
        d = mk(jobs, **opts)
        c = None
        try:
            c = collect(d)
            green, _ = verdict(c)
            if title.startswith("gates that all said"):
                _, table = verdict(c)
                green = green and any(t["part"] == "gates" and t["status"].startswith("LEFT OUT") for t in table) and len(c["leftout"]) == 2
            if archive_case:
                import io, contextlib
                buf = io.StringIO()
                with contextlib.redirect_stdout(buf):
                    failed(d, "k5")
                green = buf.getvalue().split("\t")[1:2] == ["core"]
        except Exception as e:  # a crash is a failure of the case, whatever it wanted
            green = None
            print(f"  (crashed on {title}: {e!r})")
        shutil.rmtree(d)
        mark = "ok  " if green is not None and green == want_green else "FAIL"
        bad += mark == "FAIL"
        why = ""
        if not green and c:
            first = (c["problems"] or [m["why"] for m in c["missing"]] or [r["name"] for r in c["reds"] if not r["known"]] or ["a part failed"])[0]
            why = f" — {first[:110]}"
        print(f"{mark} {title}: {'GREEN' if green else 'RED'} (want {'GREEN' if want_green else 'RED'}){why}")
    # The tables lint_tables.py checks before a run (gates.tsv, feature-sets.tsv): each bad row must be refused.
    sys.path.insert(0, HERE)
    import lint_tables
    good_g = "linux\tg\tkessel-term\tno\ttrue\n"
    good_f = "kessel-term\tw\t--all-features\tlinux,mac\n"
    lint_cases = {
        "lint: the tables as they are (must pass)": (open(os.path.join(HERE, "gates.tsv")).read(), open(os.path.join(HERE, "feature-sets.tsv")).read(), 0),
        "lint: a gates row without its command": ("linux\tg\tkessel-term\tno\n", good_f, 1),
        "lint: a gates row with a mistyped lane": ("linx\tg\tkessel-term\tno\ttrue\n", good_f, 1),
        "lint: may-skip other than yes or no": ("linux\tg\tkessel-term\tmaybe\ttrue\n", good_f, 1),
        "lint: two gates with one name": (good_g + good_g, good_f, 1),
        "lint: a feature set with a mistyped lane": (good_g, "kessel-term\tw\t--all-features\tlinx\n", 1),
        "lint: a feature set without its flags": (good_g, "kessel-term\tw\tlinux\n", 1),
    }
    import io, contextlib
    for title, (g, f, want) in lint_cases.items():
        d = tempfile.mkdtemp(prefix="fr-lint-")
        open(os.path.join(d, "g.tsv"), "w").write(g)
        open(os.path.join(d, "f.tsv"), "w").write(f)
        with contextlib.redirect_stdout(io.StringIO()):
            got = lint_tables.main(os.path.join(d, "g.tsv"), os.path.join(d, "f.tsv"))
        shutil.rmtree(d)
        mark = "ok  " if got == want else "FAIL"
        bad += mark == "FAIL"
        print(f"{mark} {title}: exit {got} (want {want})")
    # The job scripts' refusals (selftest-jobs.sh: bash and git only, a fake cargo that fails the case if called).
    import subprocess
    r = subprocess.run(["bash", os.path.join(HERE, "selftest-jobs.sh")], capture_output=True, text=True, env=dict(os.environ, FR_NO_TICKER="1"))
    print(r.stdout.rstrip())
    jobs_ok = r.returncode == 0
    bad += 0 if jobs_ok else 1
    total = len(cases) + len(lint_cases) + 1
    print(f"selftest: {total - bad} of {total} as expected")
    return 1 if bad else 0


if __name__ == "__main__":
    a = sys.argv[1:]
    if len(a) >= 2 and a[0] == "report":
        sys.exit(report(a[1]))
    if len(a) >= 3 and a[0] == "failed":
        failed(a[1], a[2])
        sys.exit(0)
    if a and a[0] == "selftest":
        sys.exit(selftest())
    if a and a[0] == "check-known":
        # check-known [FILE [VERSION]]: with a version, a row it has expired is an error too.
        rows_, exp_, errs = load_known(a[1] if len(a) > 1 else os.path.join(HERE, "known-reds.tsv"), a[2] if len(a) > 2 else "0.0.0")
        errs += [f"row {k['row']} expired at {k['expiry']} for version {a[2]}: {k['name']} (remove it, or fix the red)" for k in exp_]
        print("\n".join(errs) or "known-reds.tsv: ok")
        sys.exit(1 if errs else 0)
    print(__doc__)
    sys.exit(2)
