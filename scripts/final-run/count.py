#!/usr/bin/env python3
"""count.py: the final run's counter. Reads what the jobs left (JUnit, vitest JSON, tests/cli
result rows, the logs' "FR " lines) and counts it; an exit code is never read as a result.

  count.py report <run dir>              report.md + report.json in <run dir>; exit 0 only when
                                         every expected shard reported and no red is new
  count.py failed <run dir> <brand>      the brand's red Rust tests from its shards, one
                                         "<archive>\\t<binary-id>\\t<test>" line each (for the retry job)

A shard that left no result counts as MISSING, and a part with a missing shard is FAIL."""
import glob
import json
import os
import re
import sys
import xml.etree.ElementTree as ET
from collections import defaultdict

HERE = os.path.dirname(os.path.abspath(__file__))
PART_ORDER = ["daemon-unit", "daemon-int", "core", "crates", "features", "one-process", "cli", "web", "web-typecheck", "mac-core"]


def rust_part(archive, binary_id):
    if archive == "features":
        return "features"
    if archive == "mac":
        return "mac-core"
    crate, _, rest = binary_id.partition("::")
    if crate == "k2-daemon":
        return "daemon-unit" if (not rest or rest.startswith("bin/")) else "daemon-int"
    if crate == "k2-core":
        return "core"
    return "crates"


def load_jobs(run):
    jobs = []
    with open(os.path.join(run, "jobs.tsv")) as f:
        for line in f:
            if not line.strip() or line.startswith("#"):
                continue
            name, jid, kind, brand, part, slot, submitted = (line.rstrip("\n").split("\t") + [""] * 7)[:7]
            d = os.path.join(run, "jobs", name)
            j = dict(name=name, id=jid, kind=kind, brand=brand, part=part, slot=slot, dir=d, submitted=int(submitted or 0))
            j["get"] = {}
            if os.path.exists(os.path.join(d, "get.json")):
                try:
                    j["get"] = json.load(open(os.path.join(d, "get.json")))
                except ValueError:
                    pass
            j["log"] = open(os.path.join(d, "log.txt"), errors="replace").read() if os.path.exists(os.path.join(d, "log.txt")) else ""
            j["done"] = "FR JOB DONE" in j["log"] or "FR BUILD DONE" in j["log"]
            jobs.append(j)
    return jobs


def find(j, pattern):
    return sorted(glob.glob(os.path.join(j["dir"], "**", pattern), recursive=True))


def junit_cases(path, archive):
    out = []
    try:
        root = ET.parse(path).getroot()
    except (ET.ParseError, OSError):
        return None
    for suite in root.iter("testsuite"):
        bid = suite.get("name", "")
        for case in suite.iter("testcase"):
            kids = {c.tag for c in case}
            if kids & {"failure", "error"}:
                st = "failed"
            elif "skipped" in kids:
                st = "skipped"
            else:
                st = "passed"
            msg = ""
            for c in case:
                if c.tag in ("failure", "error"):
                    msg = (c.get("message") or c.get("type") or "")[:300]
            out.append(dict(archive=archive, binary=bid, test=case.get("name", ""), status=st,
                            secs=float(case.get("time") or 0), msg=msg))
    return out


def version_key(v):
    """0.47.7-rc.2 < 0.47.7 < 0.47.8: (numbers, 0 for a pre-release / 1 for the release, its rest)."""
    main, _, pre = (v or "0").strip().lstrip("v").partition("-")
    nums = tuple(int(x) for x in re.findall(r"\d+", main)[:3])
    return (nums, 0 if pre else 1, tuple(int(x) if x.isdigit() else x for x in re.split(r"[.]", pre)) if pre else ())


def load_known(version):
    """The rows of known-reds.tsv; a row whose expiry the commit's version has reached is kept
    aside (expired: its reds count as new again)."""
    rows, expired = [], []
    p = os.path.join(HERE, "known-reds.tsv")
    for line in open(p):
        if not line.strip() or line.startswith("#"):
            continue
        c = line.rstrip("\n").split("\t")
        if len(c) < 6 or not c[5].strip():
            raise SystemExit(f"known-reds.tsv: a row needs 6 tab-separated columns, the last its expiry: {line!r}")
        part, brand, name, reason, fix, expiry = c[:6]
        rx = re.compile(name[3:]) if name.startswith("re:") else None
        row = dict(part=part, brand=brand, name=name, rx=rx, reason=reason, fix=fix, expiry=expiry, seen=0)
        (expired if version and version_key(version) >= version_key(expiry) else rows).append(row)
    return rows, expired


def load_web_base(run, brand):
    """The web reds of a base run (--web-base): {name: base commit}. Accepts the K5 suite's
    result.json shape ({commit, failed: [[file, test, message]...]})."""
    p = os.path.join(run, f"web-base-{brand}.json")
    if not os.path.exists(p):
        return None, None
    d = json.load(open(p))
    names = set()
    for f, t, *_ in d.get("failed", []):
        f = f[f.find("src/"):] if "src/" in f else f
        names.add(f"{f} > {t}")
    for f, *_ in d.get("filefail", []):
        f = f[f.find("src/"):] if "src/" in f else f
        names.add(f"{f} (whole file)")
    return names, (d.get("commit") or "")[:10]


def known_for(known, part, brand, name):
    for k in known:
        if k["part"] not in (part, "*") or k["brand"] not in (brand, "*"):
            continue
        if (k["rx"] and k["rx"].search(name)) or (not k["rx"] and k["name"] == name):
            return k
    return None


def collect(run):
    jobs = load_jobs(run)
    meta0 = json.load(open(os.path.join(run, "run.json"))) if os.path.exists(os.path.join(run, "run.json")) else {}
    brands = sorted({j["brand"] for j in jobs if j["brand"]} | {p["brand"] for p in meta0.get("planned", [])})
    rows = defaultdict(lambda: dict(passed=0, failed=0, known=0, skipped=0, ignored=0, missing=0, expected_shards=0, reported_shards=0, notes=[]))
    reds = []          # every red, with known/new
    slow = []
    missing_shards = []
    leftout = set()
    oneproc_reds = []
    times = defaultdict(lambda: dict(jobs=0, busy=0, first=None, last=None, nodes=set()))
    meta = json.load(open(os.path.join(run, "run.json"))) if os.path.exists(os.path.join(run, "run.json")) else {}
    known, expired = load_known(meta.get("version"))
    web_base = {b: load_web_base(run, b) for b in brands}
    web_base_hit = defaultdict(set)
    passed_in_shards = defaultdict(set)   # brand -> {(binary, test)} that passed in a shard

    def t(part, brand, j):
        g = j["get"]
        k = (brand, part)
        tm = times[k]
        tm["jobs"] += 1
        tm["busy"] += int(g.get("durationSecs") or 0)
        s, e = j["submitted"] or g.get("createdAt"), g.get("endedAt")
        if s:
            tm["first"] = s if tm["first"] is None else min(tm["first"], s)
        if e:
            tm["last"] = e if tm["last"] is None else max(tm["last"], e)
        if g.get("node"):
            tm["nodes"].add(g["node"])

    def red(part, brand, name, job, msg=""):
        k = known_for(known, part, brand, name)
        if k:
            k["seen"] += 1
        reason, fix = (k["reason"], k["fix"]) if k else ("", "")
        if not k and part == "web" and web_base.get(brand, (None,))[0] is not None and name in web_base[brand][0]:
            web_base_hit[brand].add(name)
            k = True
            reason, fix = f"red on the base {web_base[brand][1]} too", "(old debt; see the base run)"
        if not k:
            x = known_for(expired, part, brand, name)
            if x:
                x["seen"] += 1
                reason = f"EXPIRED known-red row (gone by {x['expiry']}): {x['reason']}"
        rows[(brand, part)]["known" if k else "failed"] += 1
        reds.append(dict(part=part, brand=brand, name=name, job=job, msg=msg, known=bool(k), reason=reason, fix=fix))

    for j in jobs:
        b, kind = j["brand"], j["kind"]
        if kind == "build":
            t("build", b, j)
            continue
        if kind == "shard":
            for a in ("main", "features"):
                parts_here = set()
                ex = os.path.join(j["dir"], f"expected-{a}.txt")
                ex_files = find(j, f"expected-{a}.txt")
                expected = set()
                if ex_files:
                    for line in open(ex_files[0]):
                        bid, _, name = line.strip().partition(" ")
                        if name:
                            expected.add((bid, name))
                ign = find(j, f"ignored-{a}.txt")
                if ign:
                    for line in open(ign[0]):
                        bid, _, name = line.strip().partition(" ")
                        if name:
                            rows[(b, rust_part(a, bid))]["ignored"] += 1
                jf = find(j, f"junit-{a}.xml")
                cases = junit_cases(jf[0], a) if jf else None
                for bid, _ in expected:
                    parts_here.add(rust_part(a, bid))
                if cases is None and ex_files and not expected and re.search(rf"^FR SUMMARY {a} none:", j["log"], re.M):
                    continue  # a targeted run whose filter names nothing in this archive
                if cases is None:
                    for p in parts_here or ({"features"} if a == "features" else {"daemon-unit", "daemon-int", "core", "crates"}):
                        rows[(b, p)]["expected_shards"] += 1
                    missing_shards.append(dict(brand=b, part=f"rust {a}", job=j["name"], why="no JUnit (job " + (j["get"].get("state") or "not finished") + ")"))
                    for bid, name in expected:
                        rows[(b, rust_part(a, bid))]["missing"] += 1
                    continue
                seen = set()
                for c in cases:
                    p = rust_part(a, c["binary"])
                    parts_here.add(p)
                    seen.add((c["binary"], c["test"]))
                    if c["status"] == "passed":
                        rows[(b, p)]["passed"] += 1
                        passed_in_shards[b].add((c["binary"], c["test"]))
                    elif c["status"] == "skipped":
                        rows[(b, p)]["skipped"] += 1
                    else:
                        red(p, b, f"{c['binary']} {c['test']}", j["name"], c["msg"])
                    slow.append((c["secs"], b, p, f"{c['binary']} {c['test']}"))
                for bid, name in expected - seen:
                    rows[(b, rust_part(a, bid))]["missing"] += 1
                for p in parts_here:
                    rows[(b, p)]["expected_shards"] += 1
                    rows[(b, p)]["reported_shards"] += 1
                    t(p, b, j)
        elif kind == "web":
            rows[(b, "web")]["expected_shards"] += 1
            t("web", b, j)
            vj = find(j, "vitest.json")
            m = re.search(r"FR WEB TYPECHECK (pass|fail)", j["log"])
            if m:
                rows[(b, "web-typecheck")]["passed" if m.group(1) == "pass" else "failed"] += 1
                if m.group(1) == "fail":
                    red("web-typecheck", b, "typecheck:web", j["name"])
            if not vj:
                missing_shards.append(dict(brand=b, part="web", job=j["name"], why="no vitest JSON"))
                continue
            d = json.load(open(vj[0]))
            rows[(b, "web")]["reported_shards"] += 1
            for f in d.get("testResults", []):
                fn = re.sub(r"^.*?/work/src/", "", f["name"])  # the job's checkout
                if fn.startswith("/"):
                    fn = fn[fn.find("/src/") + 1:] if "/src/" in fn else os.path.basename(fn)
                bad = False
                for a in f.get("assertionResults", []):
                    s = a.get("status")
                    name = f"{fn} > {a.get('fullName')}"
                    if s == "passed":
                        rows[(b, "web")]["passed"] += 1
                    elif s == "failed":
                        bad = True
                        red("web", b, name, j["name"], " ".join(a.get("failureMessages") or [])[:300])
                    else:
                        rows[(b, "web")]["skipped"] += 1
                    if a.get("duration"):
                        slow.append((a["duration"] / 1000.0, b, "web", name))
                if f.get("status") == "failed" and not bad:
                    red("web", b, f"{fn} (whole file)", j["name"], (f.get("message") or "")[:300])
        elif kind == "cli":
            rows[(b, "cli")]["expected_shards"] += 1
            t("cli", b, j)
            for m in re.finditer(r"^FR CLI LEFTOUT (\S+) \| (.*)$", j["log"], re.M):
                leftout.add((m.group(1), m.group(2)))
            tsv = find(j, "cli.tsv")
            if not tsv or not j["done"]:
                missing_shards.append(dict(brand=b, part="cli", job=j["name"], why="the job did not finish its list" if tsv else "no cli.tsv"))
            if not tsv:
                continue
            if j["done"]:
                rows[(b, "cli")]["reported_shards"] += 1
            for line in open(tsv[0]):
                c = line.rstrip("\n").split("\t")
                if len(c) < 4:
                    continue
                script, mode, res, secs = c[:4]
                slow.append((float(secs), b, "cli", f"{script} ({mode})"))
                if res == "pass":
                    rows[(b, "cli")]["passed"] += 1
                else:
                    red("cli", b, f"{script} {mode}", j["name"], res)
        elif kind == "oneproc":
            rows[(b, "one-process")]["expected_shards"] += 1
            t("one-process", b, j)
            files = find(j, "oneproc-*.tsv")
            if not files or not j["done"]:
                missing_shards.append(dict(brand=b, part="one-process", job=j["name"], why="no result"))
            else:
                rows[(b, "one-process")]["reported_shards"] += 1
            alone = {}
            for m in re.finditer(r"^FR ONEPROC-ALONE (\S+) \| (.+?) \| (\w+) (\w+)$", j["log"], re.M):
                alone[(m.group(1), m.group(2))] = (m.group(3), m.group(4))
            for m in re.finditer(r"^FR ONEPROC (\S+) \| (.*)$", j["log"], re.M):
                if "no result line" in m.group(2) or "MISSING" in m.group(2):
                    rows[(b, "one-process")]["notes"].append(f"{m.group(1)}: {m.group(2)}")
            names = {re.sub(r"[^A-Za-z0-9_.-]", "_", m.group(1)): m.group(1)
                     for m in re.finditer(r"^FR ONEPROC (\S+) \|", j["log"], re.M)}
            for f in files:
                owner = names.get(os.path.basename(f)[len("oneproc-"):-len(".tsv")], os.path.basename(f))
                for line in open(f):
                    name, _, st = line.rstrip("\n").partition("\t")
                    if st == "ok":
                        rows[(b, "one-process")]["passed"] += 1
                    elif st == "ignored":
                        rows[(b, "one-process")]["ignored"] += 1
                    elif st == "FAILED":
                        a1, a2 = alone.get((owner, name), ("?", "?"))
                        in_shard = (owner, name) in passed_in_shards[b]
                        k = known_for(known, "one-process", b, f"{owner} {name}")
                        if k:
                            k["seen"] += 1
                        oneproc_reds.append(dict(brand=b, binary=owner, test=name, alone=f"{a1} {a2}", shard_passed=in_shard,
                                                 known=bool(k), reason=k["reason"] if k else ""))
                        # New here = red only when sharing the process (green in its shard) and
                        # not on the list; red in its shard too is counted there already.
                        rows[(b, "one-process")]["failed" if (in_shard and not k) else "known"] += 1
        elif kind == "mac":
            rows[(b, "mac-core")]["expected_shards"] += 1
            t("mac-core", b, j)
            jf = find(j, "junit-mac.xml")
            cases = junit_cases(jf[0], "mac") if jf else None
            if cases is None:
                missing_shards.append(dict(brand=b, part="mac-core", job=j["name"], why="no JUnit"))
                continue
            rows[(b, "mac-core")]["reported_shards"] += 1
            for c in cases:
                name = f"{c['binary']} {c['test']}"
                if c["status"] == "passed":
                    rows[(b, "mac-core")]["passed"] += 1
                elif c["status"] == "skipped":
                    rows[(b, "mac-core")]["skipped"] += 1
                else:
                    red("mac-core", b, name, j["name"], c["msg"])
                slow.append((c["secs"], b, "mac-core", name))
            ig = find(j, "ignored-mac.txt")
            if ig:
                rows[(b, "mac-core")]["ignored"] += sum(1 for l in open(ig[0]) if " " in l.strip())

    # Jobs the run meant to send and never did (a build that didn't start, a refused
    # submit): each one is a missing shard of its part.
    sent = {j["name"] for j in jobs}
    part_of = {"shard": "rust (every part)", "oneproc": "one-process", "cli": "cli", "web": "web", "mac": "mac-core", "build": "build"}
    for pl in meta.get("planned", []):
        if pl["name"] in sent:
            continue
        missing_shards.append(dict(brand=pl["brand"], part=part_of.get(pl["kind"], pl["kind"]), job=pl["name"], why="never sent (its build failed or the submit was refused)"))
        parts = {"shard": ["daemon-unit", "daemon-int", "core", "crates", "features"], "oneproc": ["one-process"], "cli": ["cli"], "web": ["web"], "mac": ["mac-core"]}.get(pl["kind"], [])
        for p in parts:
            rows[(pl["brand"], p)]["expected_shards"] += 1
    # Retries: the labels for the reds.
    retries = {}
    for j in jobs:
        if j["kind"] != "retry":
            continue
        for f in find(j, "retry.tsv"):
            for line in open(f):
                a, bid, name, r1, r2 = (line.rstrip("\n").split("\t") + [""] * 5)[:5]
                lab = "red alone (real)" if (r1, r2) == ("fail", "fail") else "green alone (interference)" if (r1, r2) == ("pass", "pass") else "flaky"
                retries[(j["brand"], f"{bid} {name}")] = lab
    for r in reds:
        r["retry"] = retries.get((r["brand"], r["name"]), "")
    # Phases: from the first submit to the last end of each kind of job.
    phases = {}
    for kind in ("build", "shard", "oneproc", "retry", "cli", "web", "mac"):
        js = [j for j in jobs if j["kind"] == kind]
        if not js:
            continue
        s0 = [j["submitted"] for j in js if j["submitted"]]
        st = [j["get"].get("startedAt") for j in js if j["get"].get("startedAt")]
        e = [j["get"].get("endedAt") for j in js if j["get"].get("endedAt")]
        phases[kind] = dict(jobs=len(js), first_submit=min(s0) if s0 else None, first_start=min(st) if st else None,
                            last_end=max(e) if e else None, busy=sum(int(j["get"].get("durationSecs") or 0) for j in js),
                            queued=sum(int(j["get"].get("queueSecs") or 0) for j in js), unfinished=sum(1 for j in js if not j["get"].get("endedAt")))
    base_gone = {b: sorted(web_base[b][0] - web_base_hit[b]) for b in brands if web_base.get(b, (None,))[0] is not None}
    return dict(jobs=jobs, brands=brands, rows=rows, reds=reds, slow=slow, missing_shards=missing_shards,
                leftout=sorted(leftout), oneproc_reds=oneproc_reds, times=times, known=known, expired=expired,
                phases=phases, web_base={b: v[1] for b, v in web_base.items() if v[0] is not None}, base_gone=base_gone, meta=meta)


def fmt_secs(s):
    s = int(s or 0)
    return f"{s // 3600}h{s % 3600 // 60:02d}m" if s >= 3600 else f"{s // 60}m{s % 60:02d}s"


def report(run):
    import time
    t_count = time.time()
    c = collect(run)
    rows, times = c["rows"], c["times"]
    out = []
    meta = json.load(open(os.path.join(run, "run.json"))) if os.path.exists(os.path.join(run, "run.json")) else {}
    ends = [j["get"].get("endedAt") for j in c["jobs"] if j["get"].get("endedAt")]
    start = meta.get("started")
    wall = (max(ends) - start) if (ends and start) else None
    out.append(f"# Final run {meta.get('sha', '')[:10]}\n")
    out.append(f"Started {meta.get('startedIso', '?')}; wall clock {fmt_secs(wall) if wall else '?'}; {len(c['jobs'])} jobs.\n")
    out.append("Counts are read from JUnit, vitest JSON and tests/cli result rows, never from exit codes. "
               "`failed` = red and not on known-reds.tsv; `known` = red and on it (or, one process only: green in its shard).\n")
    out.append("| brand | part | passed | failed (new) | known | skipped | ignored | missing tests | shards | status | wall | job time | nodes |")
    out.append("|---|---|--:|--:|--:|--:|--:|--:|--:|---|--:|--:|--:|")
    verdict_ok = True
    table = []
    for b in c["brands"]:
        for p in PART_ORDER:
            if (b, p) not in rows:
                continue
            r = rows[(b, p)]
            tm = times.get((b, p), {})
            shards_ok = r["reported_shards"] >= r["expected_shards"]
            status = "PASS"
            if not shards_ok or r["missing"]:
                status = "FAIL (missing)"
            elif r["failed"]:
                status = "FAIL"
            if status != "PASS":
                verdict_ok = False
            w = (tm["last"] - tm["first"]) if tm and tm.get("first") and tm.get("last") else None
            table.append(dict(brand=b, part=p, **{k: v for k, v in r.items() if k != "notes"}, notes=r["notes"], status=status,
                              wall=w, busy=tm.get("busy", 0) if tm else 0, nodes=sorted(tm.get("nodes", [])) if tm else []))
            out.append(f"| {b} | {p} | {r['passed']} | {r['failed']} | {r['known']} | {r['skipped']} | {r['ignored']} | {r['missing']} | "
                       f"{r['reported_shards']}/{r['expected_shards']} | {status} | {fmt_secs(w) if w else '-'} | {fmt_secs(tm.get('busy', 0)) if tm else '-'} | {len(tm.get('nodes', [])) if tm else 0} |")
    for b in c["brands"]:
        tm = times.get((b, "build"))
        if tm:
            out.append(f"\nBuild {b}: {tm['jobs']} jobs, wall {fmt_secs((tm['last'] or 0) - (tm['first'] or 0)) if tm['last'] else '?'}, job time {fmt_secs(tm['busy'])}.")
    left = c["leftout"] and len(c["leftout"]) or 0
    left += len(meta.get("leftOut", []))
    whole = "" if not left else f" — for the parts that ran only: {left} parts or suites were LEFT OUT (listed below), so this is not a complete final run"
    out.append(f"\n**Verdict: {'GREEN (every shard counted, no new red)' if verdict_ok else 'NOT GREEN'}{whole}**\n")
    out.append("## Wall clock per phase\n")
    out.append("From the first job's submit to the last job's end, per kind of job; job time is the sum of the jobs' run time, queued the sum of their waits.\n")
    out.append("| phase | jobs | first start after the run's start | ended after the run's start | wall | job time | queued | unfinished |\n|---|--:|--:|--:|--:|--:|--:|--:|")
    st = meta.get("started") or 0
    for k, ph in c["phases"].items():
        a = (ph["first_submit"] or 0)
        out.append(f"| {k} | {ph['jobs']} | {fmt_secs((ph['first_start'] or st) - st)} | {fmt_secs((ph['last_end'] or st) - st) if ph['last_end'] else '-'} | "
                   f"{fmt_secs(ph['last_end'] - a) if ph['last_end'] and a else '-'} | {fmt_secs(ph['busy'])} | {fmt_secs(ph['queued'])} | {ph['unfinished']} |")
    out.append("| counting | - | - | - | COUNTING_SECS | - | - | - |")
    if c["missing_shards"]:
        out.append("## Missing shards (each one is a FAIL)\n")
        for m in c["missing_shards"]:
            out.append(f"- {m['brand']} {m['part']}: {m['job']}: {m['why']}")
    new = [r for r in c["reds"] if not r["known"]]
    out.append(f"\n## New reds ({len(new)})\n")
    for r in sorted(new, key=lambda r: (r["brand"], r["part"], r["name"])):
        out.append(f"- {r['brand']} {r['part']}: `{r['name']}` {('— ' + r['retry']) if r['retry'] else ''} ({r['job']}) {r['msg'][:160]}")
    kn = [r for r in c["reds"] if r["known"]]
    out.append(f"\n## Known reds seen ({len(kn)})\n")
    agg = defaultdict(int)
    for r in kn:
        agg[(r["brand"], r["part"], r["reason"], r["fix"])] += 1
    for (b, p, why, fix), n in sorted(agg.items()):
        out.append(f"- {b} {p}: {n} × {why} (fix: {fix})")
    if c["expired"]:
        out.append(f"\n## Expired known-red rows ({len(c['expired'])}): their reds count as new\n")
        for k in c["expired"]:
            out.append(f"- {k['brand']} {k['part']}: `{k['name']}` was to be gone by {k['expiry']} ({k['fix']}); red this run: {k['seen']}")
    for b, base in c["web_base"].items():
        gone = c["base_gone"].get(b, [])
        out.append(f"\n## Web {b}: compared with the base {base}\n")
        out.append(f"New = red now and not red on the base. Red on the base and not red now: {len(gone)} (fixed, renamed or gone)."
                   + ("".join(f"\n- `{n[:200]}`" for n in gone[:30])) + (f"\n- … and {len(gone) - 30} more (report.json)" if len(gone) > 30 else ""))
    for b in c["brands"]:
        if (b, "web") in rows and b not in c["web_base"]:
            out.append(f"\nWeb {b}: no base given (--web-base {b}=FILE), so every web red counts as new.")
    unseen = [k for k in c["known"] if not k["seen"] and not k["rx"]]
    if unseen:
        out.append(f"\n## Known reds not red this run ({len(unseen)}): fixed, or not run\n")
        for k in unseen[:60]:
            out.append(f"- {k['brand']} {k['part']}: `{k['name']}` ({k['fix']})")
        if len(unseen) > 60:
            out.append(f"- … and {len(unseen) - 60} more (report.json)")
    out.append(f"\n## Red only when tests share one process ({len(c['oneproc_reds'])})\n")
    out.append("Each test binary ran once with all its tests in one process (as cargo test runs it); each red one then ran alone twice.\n")
    for r in c["oneproc_reds"]:
        lab = "red alone too (real)" if r["alone"] == "fail fail" else "green alone (interference)" if r["alone"] == "pass pass" else f"alone: {r['alone']}"
        out.append(f"- {r['brand']} `{r['binary']}` `{r['test']}`: {lab}; in its shard: {'passed' if r['shard_passed'] else 'not passed'}{' (known: ' + r['reason'] + ')' if r['known'] else ''}")
    out.append("\n## Left out\n")
    for name, why in c["leftout"]:
        out.append(f"- tests/cli/{name}: {why}")
    for n in meta.get("leftOut", []):
        out.append(f"- {n}")
    out.append("\n## Slowest 20 tests\n")
    out.append("| secs | brand | part | test |\n|--:|---|---|---|")
    for s, b, p, name in sorted(c["slow"], reverse=True)[:20]:
        out.append(f"| {s:.1f} | {b} | {p} | `{name[:150]}` |")
    out.append("\n## Jobs\n")
    out.append("| job | id | node | state | exit | queued | ran |\n|---|---|---|---|--:|--:|--:|")
    for j in c["jobs"]:
        g = j["get"]
        out.append(f"| {j['name']} | {j['id']} | {g.get('node', '')} | {g.get('state', 'unfinished')} | {g.get('exit', '')} | {fmt_secs(g.get('queueSecs'))} | {fmt_secs(g.get('durationSecs'))} |")
    counting = time.time() - t_count
    out = [l.replace("COUNTING_SECS", f"{counting:.1f}s") for l in out]
    open(os.path.join(run, "report.md"), "w").write("\n".join(out) + "\n")
    js = dict(sha=meta.get("sha"), version=meta.get("version"), wallSecs=wall, countingSecs=round(counting, 1),
              phases={k: dict(v) for k, v in c["phases"].items()}, webBase=c["web_base"], webBaseNoLongerRed=c["base_gone"],
              expiredKnownRows=[dict(part=k["part"], brand=k["brand"], name=k["name"], expiry=k["expiry"], seen=k["seen"]) for k in c["expired"]], verdict="green" if verdict_ok else "not green",
              table=[dict(t, nodes=t["nodes"]) for t in table], missingShards=c["missing_shards"],
              reds=c["reds"], oneProcessReds=c["oneproc_reds"], leftOut=[f"tests/cli/{n}: {w}" for n, w in c["leftout"]] + meta.get("leftOut", []),
              slowest=[dict(secs=s, brand=b, part=p, test=n) for s, b, p, n in sorted(c["slow"], reverse=True)[:20]],
              knownNotSeen=[dict(part=k["part"], brand=k["brand"], name=k["name"]) for k in unseen],
              jobs=[dict(name=j["name"], id=j["id"], kind=j["kind"], brand=j["brand"], node=j["get"].get("node"), state=j["get"].get("state"),
                         exit=j["get"].get("exit"), queueSecs=j["get"].get("queueSecs"), durationSecs=j["get"].get("durationSecs")) for j in c["jobs"]])
    json.dump(js, open(os.path.join(run, "report.json"), "w"), indent=1, default=list)
    print("\n".join(out[:4 + len(table) + 4]))
    return 0 if verdict_ok else 1


def failed(run, brand):
    c = collect(run)
    seen = set()
    for r in c["reds"]:
        if r["brand"] != brand or r["part"] not in ("daemon-unit", "daemon-int", "core", "crates", "features"):
            continue
        bid, _, test = r["name"].partition(" ")
        a = "features" if r["part"] == "features" else "main"
        if (a, bid, test) not in seen:
            seen.add((a, bid, test))
            print(f"{a}\t{bid}\t{test}")


if __name__ == "__main__":
    if len(sys.argv) >= 3 and sys.argv[1] == "report":
        sys.exit(report(sys.argv[2]))
    if len(sys.argv) >= 4 and sys.argv[1] == "failed":
        failed(sys.argv[2], sys.argv[3])
        sys.exit(0)
    print(__doc__)
    sys.exit(2)
