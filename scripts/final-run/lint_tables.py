#!/usr/bin/env python3
"""lint_tables.py <gates.tsv> <feature-sets.tsv>: the final run's tables are checked before any job is
sent. Exit 1 with every bad row named; nothing in them is ever skipped quietly."""
import re, sys


def rows(path):
    for n, line in enumerate(open(path), 1):
        if line.startswith("#") or not line.strip():
            continue
        yield n, line.rstrip("\n").split("\t")


def main(gates, feats):
    bad, names = [], set()
    for n, c in rows(gates):
        if len(c) != 5 or not all(x.strip() for x in c):
            bad.append(f"gates.tsv line {n}: needs 5 non-empty tab-separated columns (lane, name, crate, may-skip, command)")
            continue
        lane, name, crate, skip, cmd = c
        if lane not in ("linux", "mac", "both", "msrv"):
            bad.append(f"gates.tsv line {n}: lane {lane!r} is not linux, mac, both or msrv")
        if name in names:
            bad.append(f"gates.tsv line {n}: the name {name!r} is used twice")
        names.add(name)
        if skip not in ("yes", "no"):
            bad.append(f"gates.tsv line {n}: may-skip must be yes or no")
        if crate != "-" and not re.match(r"^[A-Za-z0-9_-]+$", crate):
            bad.append(f"gates.tsv line {n}: crate {crate!r} is not a crate name or -")
    seen = set()
    for n, c in rows(feats):
        if len(c) != 4 or not all(x.strip() for x in c):
            bad.append(f"feature-sets.tsv line {n}: needs 4 non-empty tab-separated columns (crate, name, flags or -, lanes)")
            continue
        crate, name, flags, lanes = c
        if not set(lanes.split(",")) <= {"linux", "mac"} or not lanes:
            bad.append(f"feature-sets.tsv line {n}: lanes {lanes!r} must be linux, mac or linux,mac")
        if (crate, name) in seen:
            bad.append(f"feature-sets.tsv line {n}: {crate} {name} twice")
        seen.add((crate, name))
        if flags != "-" and not flags.startswith("--"):
            bad.append(f"feature-sets.tsv line {n}: flags {flags!r} must be cargo flags or -")
    print("\n".join(bad) or "tables: ok")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main(*sys.argv[1:3]))
