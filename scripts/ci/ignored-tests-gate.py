#!/usr/bin/env python3
"""ignored-tests-gate.py: all-shipped-crates ignored Rust test manifest gate.

Single source of truth: scripts/ci/ignored-tests.tsv
Every #[ignore] and #[cfg_attr(..., ignore...)] test across all shipped
workspace crates must be listed with its runner (checked-in script or parent
test), benchmark/tool/cfg-attr/manual-hw/known-issue classification, or tracked
legacy gap under a strict ratcheting ceiling.

Subcommands:
  check-offline    Fast (<1s, zero cargo) manifest, source-walk, script,
                   child-helper, ceiling, and 60-day freshness check.
  check-compiled   Compare compiled ignored tests from cargo nextest JSON
                   (--nextest-json) or libtest logs (--libtest-list /
                   --gate-logs) against the active manifest rows for the
                   target OS and features.
  check-gate-logs  Shorthand for scripts/test-gate-linux.sh log verification
                   (k2-core, k2-sql, k2-daemon lib/bins + integration list).

Reads files directly on disk with zero git calls so compute nodes work.
"""

from __future__ import annotations

import argparse
import dataclasses
import datetime
import json
import os
import pathlib
import re
import sys
import tomllib

# Ratcheting ceiling for `unscripted-legacy` entries (burn down to 0).
UNSCRIPTED_CEILING = 47

# Ratcheting ceiling for unscripted real-Postgres drills (burn down to 0).
# Every new ignored real-Postgres test must belong to a checked-in drills script.
UNSCRIPTED_REAL_PG_CEILING = 7

# Warn loudly when a manual-hw, known-issue, or bench entry has not been
# re-verified in more than this many days.
STALE_DAYS = 60

HEADER_COLS = (
    "crate",
    "target",
    "test_path",
    "cfg",
    "kind",
    "runner",
    "owner",
    "last_run",
    "why",
)

VALID_KINDS = {
    "script",
    "child-helper",
    "bench",
    "tool",
    "cfg-attr",
    "manual-hw",
    "known-issue",
    "unscripted-legacy",
}

FRESHNESS_KINDS = {"bench", "manual-hw", "known-issue"}
DATED_OWNER_KINDS = {"bench", "manual-hw", "known-issue", "unscripted-legacy"}
STATIC_CFG_TOKENS = {
    "any",
    "linux",
    "unix",
    "macos",
    "windows",
    "not-linux",
    "linux-gnu",
    "miri",
}

TARGET_RE = re.compile(r"^(?:lib|bin:[A-Za-z0-9_-]+|test:[A-Za-z0-9_-]+)$")
TEST_PATH_RE = re.compile(r"^[A-Za-z0-9_]+(?:::[A-Za-z0-9_]+)*$")
IDENT_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*$")
OWNER_RE = re.compile(r"^[a-z0-9][a-z0-9_-]*$")
FEATURE_RE = re.compile(r"^feature:([A-Za-z0-9_-]+)$")
DATE_RE = re.compile(r"^\d{4}-\d{2}-\d{2}$")

IGN_FILE_RE = re.compile(
    r"#\s*\[\s*(?:ignore\b|cfg_attr\s*\([^\]]*\bignore\b)", re.S
)
PATH_ATTR_RE = re.compile(r'#\s*\[\s*path\s*=\s*"([^"]+)"\s*\]')

# Comment + literal scrubber: CHAR before STR so `'"'` and `b'"'` never start a
# string, and `\\[\s\S]` handles Rust backslash-newline string continuations.
SCRUB_RE = re.compile(
    r"""
      //[^\n]*
    | /\*
    | (?<![A-Za-z0-9_])b?'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|[^'\n])|[^'\\\n])'
    | (?<![A-Za-z0-9_])(?:b|c)?r(?P<H>\#*)"[\s\S]*?"(?P=H)
    | (?<![A-Za-z0-9_])(?:b|c)?"(?:\\[\s\S]|[^"\\])*"
    """,
    re.VERBOSE,
)

STRUCT_RE = re.compile(r"\#!?\[|[\[\]{};]|\b(?:mod|fn)\s+[A-Za-z_][A-Za-z0-9_]*")
IGNORED_FLAG_RE = re.compile(r"--(?:ignored|include-ignored|run-ignored)\b")
LIBTEST_IGNORED_RE = re.compile(r"^test (\S+) \.\.\. ignored\b")
LIBTEST_RUNNING_RE = re.compile(r"^\s*Running\s+(?:unittests\s+)?(\S+)\s+\(")

REAL_PG_NAME_RE = re.compile(r"(?:real_pg|real_move)", re.IGNORECASE)
REAL_PG_ENV_RE = re.compile(
    r"\b(?:REALPG_[A-Z0-9_]*|REALMOVE|K2_REAL_PG|K2_GATE_REALPG_[A-Z0-9_]*)\b"
)
REAL_PG_BENCH_NAME_RE = re.compile(
    r"(?:_measured$|_bench(?:_|$)|^measure_|_timing)", re.IGNORECASE
)
CARGO_OR_RUNNER_RE = re.compile(
    r"\b(?:cargo|nextest|subprocess\.(?:run|Popen|check_call|check_output))\b"
)
ECHO_LINE_RE = re.compile(r"^\s*(?:echo|printf)\b")


@dataclasses.dataclass(frozen=True)
class ManifestRow:
    lineno: int
    crate: str
    target: str
    test_path: str
    cfg: str
    kind: str
    runner: str
    owner: str
    last_run: str
    why: str

    @property
    def key(self) -> tuple[str, str, str]:
        return (self.crate, self.target, self.test_path)

    @property
    def fn_name(self) -> str:
        return self.test_path.rsplit("::", 1)[-1]


@dataclasses.dataclass(frozen=True)
class SourceTest:
    crate: str
    target: str
    test_path: str
    is_cfg_attr: bool
    file_path: pathlib.Path
    lineno: int

    @property
    def key(self) -> tuple[str, str, str]:
        return (self.crate, self.target, self.test_path)


@dataclasses.dataclass(frozen=True)
class DepEdge:
    dep_key: str
    package: str
    features: tuple[str, ...]
    default_features: bool
    optional: bool
    is_dev: bool
    target_cfg: str | None


@dataclasses.dataclass
class CrateInfo:
    name: str
    member_rel: str
    dir_path: pathlib.Path
    default_features: set[str]
    all_features: dict[str, list[str]]
    targets: list[tuple[str, pathlib.Path, list[str]]]
    dep_edges: list[DepEdge] = dataclasses.field(default_factory=list)


def scrub_rust(raw: str, keep_strings: bool = False) -> str:
    """Replace Rust comments (and optionally strings/chars) with spaces,
    preserving string length and newline positions."""
    if "/*" in raw:
        parts: list[str] = []
        i = 0
        n = len(raw)
        while i < n:
            m = SCRUB_RE.search(raw, i)
            if not m:
                parts.append(raw[i:])
                break
            parts.append(raw[i : m.start()])
            tok = m.group(0)
            if tok == "/*":
                depth = 1
                j = m.end()
                while j < n and depth > 0:
                    o = raw.find("/*", j)
                    c = raw.find("*/", j)
                    if c == -1:
                        j = n
                        break
                    if o != -1 and o < c:
                        depth += 1
                        j = o + 2
                    else:
                        depth -= 1
                        j = c + 2
                seg = raw[m.start() : j]
                nl = seg.count("\n")
                parts.append("\n" * nl + " " * (len(seg) - nl))
                i = j
            elif tok.startswith("//"):
                parts.append(" " * len(tok))
                i = m.end()
            else:
                if keep_strings:
                    parts.append(tok)
                else:
                    nl = tok.count("\n")
                    parts.append("\n" * nl + " " * (len(tok) - nl))
                i = m.end()
        return "".join(parts)

    if keep_strings:
        return SCRUB_RE.sub(
            lambda m: " " * len(m.group(0))
            if m.group(0).startswith("//")
            else m.group(0),
            raw,
        )

    return SCRUB_RE.sub(
        lambda m: "\n" * m.group(0).count("\n")
        + " " * (len(m.group(0)) - m.group(0).count("\n")),
        raw,
    )


def find_matching_bracket(s: str, open_pos: int, open_ch: str, close_ch: str) -> int:
    depth = 1
    i = open_pos + 1
    while depth > 0:
        o = s.find(open_ch, i)
        c = s.find(close_ch, i)
        if c == -1:
            return len(s) - 1
        if o != -1 and o < c:
            depth += 1
            i = o + 1
        else:
            depth -= 1
            if depth == 0:
                return c
            i = c + 1
    return len(s) - 1


def _implicit_optional_features(
    features_tbl: dict[str, list[str]],
    optional_dep_keys: set[str] | None,
) -> set[str]:
    """Return optional dependency keys that Cargo exposes as implicit features
    (those not suppressed by an explicit `dep:<key>` entry in `[features]`)."""
    if not optional_dep_keys:
        return set()
    suppressed: set[str] = set()
    for subs in features_tbl.values():
        for sub in subs:
            if sub.startswith("dep:"):
                suppressed.add(sub[4:])
    return optional_dep_keys - suppressed


def resolve_default_features(
    features_tbl: dict[str, list[str]],
    optional_dep_keys: set[str] | None = None,
) -> set[str]:
    """Transitively expand Cargo's [features].default table, resolving implicit
    optional-dependency features while skipping dep: and weak crate?/feat."""
    implicit_opt = _implicit_optional_features(features_tbl, optional_dep_keys)
    resolved: set[str] = set()
    stack = list(features_tbl.get("default", []))
    while stack:
        feat = stack.pop()
        if feat.startswith("dep:"):
            continue
        if "/" in feat:
            raw_dk, _ = feat.split("/", 1)
            if not raw_dk.endswith("?") and raw_dk in implicit_opt:
                if raw_dk not in resolved:
                    resolved.add(raw_dk)
                    if raw_dk in features_tbl:
                        stack.extend(features_tbl[raw_dk])
            continue
        if feat in resolved:
            continue
        resolved.add(feat)
        if feat in features_tbl:
            stack.extend(features_tbl[feat])
    return resolved


def expand_crate_features(
    crate: CrateInfo, extra_features: set[str], no_default: bool
) -> set[str]:
    opt_keys = {e.dep_key for e in crate.dep_edges if e.optional}
    implicit_opt = _implicit_optional_features(crate.all_features, opt_keys)
    active: set[str] = set() if no_default else set(crate.default_features)
    stack = list(extra_features)
    while stack:
        feat = stack.pop()
        if feat in active:
            continue
        active.add(feat)
        if feat in crate.all_features:
            for sub in crate.all_features[feat]:
                if sub.startswith("dep:"):
                    continue
                if "/" in sub:
                    raw_dk, _ = sub.split("/", 1)
                    if not raw_dk.endswith("?") and raw_dk in implicit_opt:
                        stack.append(raw_dk)
                else:
                    stack.append(sub)
    return active


def _split_cfg_args(inner: str) -> list[str]:
    parts: list[str] = []
    depth = 0
    in_str = False
    start = 0
    for i, ch in enumerate(inner):
        if ch == '"' and (i == 0 or inner[i - 1] != "\\"):
            in_str = not in_str
        elif not in_str:
            if ch == "(":
                depth += 1
            elif ch == ")":
                depth -= 1
            elif ch == "," and depth == 0:
                parts.append(inner[start:i].strip())
                start = i + 1
    tail = inner[start:].strip()
    if tail:
        parts.append(tail)
    return parts


def target_cfg_matches(
    cfg_expr: str | None, target_os: str, target_env: str
) -> bool:
    """Evaluate a Cargo [target.<cfg>] expression against (target_os, target_env)."""
    if cfg_expr is None:
        return True
    s = cfg_expr.strip()
    if s.startswith("cfg(") and s.endswith(")"):
        s = s[4:-1].strip()
    elif "-" in s and "(" not in s and "=" not in s:
        # Plain target triple such as x86_64-unknown-linux-gnu.
        low = s.lower()
        if "linux" in low:
            return target_os == "linux"
        if "darwin" in low or "macos" in low:
            return target_os == "macos"
        if "windows" in low:
            return target_os == "windows"
        return False

    if s.startswith("all(") and s.endswith(")"):
        return all(
            target_cfg_matches(p, target_os, target_env)
            for p in _split_cfg_args(s[4:-1])
        )
    if s.startswith("any(") and s.endswith(")"):
        return any(
            target_cfg_matches(p, target_os, target_env)
            for p in _split_cfg_args(s[4:-1])
        )
    if s.startswith("not(") and s.endswith(")"):
        return not target_cfg_matches(s[4:-1], target_os, target_env)
    if s == "unix":
        return target_os in ("linux", "macos")
    if s == "windows":
        return target_os == "windows"
    m_os = re.match(r'^target_os\s*=\s*"([^"]+)"$', s)
    if m_os:
        return target_os == m_os.group(1)
    m_env = re.match(r'^target_env\s*=\s*"([^"]+)"$', s)
    if m_env:
        return target_env == m_env.group(1)
    return False


def unify_workspace_features(
    crates: dict[str, CrateInfo],
    root_pkgs: set[str],
    target_os: str,
    target_env: str,
    global_feats: set[str],
    pkg_feats: dict[str, set[str]],
    no_default: bool,
) -> dict[str, set[str]]:
    """Compute Cargo resolver-2 feature unification across root_pkgs and their
    workspace dependencies/dev-dependencies."""
    active_crates: set[str] = {p for p in root_pkgs if p in crates}
    enabled: dict[str, set[str]] = {}
    activated_opt_deps: dict[str, set[str]] = {}
    implicit_opt_by_pkg: dict[str, set[str]] = {
        name: _implicit_optional_features(
            c.all_features, {e.dep_key for e in c.dep_edges if e.optional}
        )
        for name, c in crates.items()
    }

    for pkg in active_crates:
        c = crates[pkg]
        init: set[str] = set()
        if not no_default:
            init |= c.default_features
            if "default" in c.all_features:
                init.add("default")
        imp_opt = implicit_opt_by_pkg.get(pkg, set())
        for gf in global_feats:
            if gf in c.all_features or gf in imp_opt or len(active_crates) == 1:
                init.add(gf)
        init |= pkg_feats.get(pkg, set())
        enabled[pkg] = init
        activated_opt_deps[pkg] = set()

    def ensure_crate(name: str, with_default: bool) -> bool:
        added = False
        if name not in active_crates:
            active_crates.add(name)
            enabled.setdefault(name, set())
            activated_opt_deps.setdefault(name, set())
            added = True
        if with_default:
            before = len(enabled[name])
            enabled[name] |= crates[name].default_features
            if "default" in crates[name].all_features:
                enabled[name].add("default")
            if len(enabled[name]) != before:
                added = True
        return added

    changed = True
    while changed:
        changed = False
        for pkg in list(active_crates):
            c = crates[pkg]
            cur_feats = enabled.setdefault(pkg, set())
            opt_deps = activated_opt_deps.setdefault(pkg, set())
            imp_opt = implicit_opt_by_pkg.get(pkg, set())

            edges_by_key: dict[str, list[DepEdge]] = {}
            for edge in c.dep_edges:
                if edge.is_dev and pkg not in root_pkgs:
                    continue
                if not target_cfg_matches(edge.target_cfg, target_os, target_env):
                    continue
                edges_by_key.setdefault(edge.dep_key, []).append(edge)

            for feat in list(cur_feats):
                if feat in imp_opt and feat not in opt_deps:
                    opt_deps.add(feat)
                    changed = True
                if feat not in c.all_features:
                    continue
                for sub in c.all_features[feat]:
                    if sub.startswith("dep:"):
                        dk = sub[4:]
                        if dk not in opt_deps:
                            opt_deps.add(dk)
                            changed = True
                    elif "/" in sub:
                        raw_dk, dep_feat = sub.split("/", 1)
                        weak = raw_dk.endswith("?")
                        dk = raw_dk[:-1] if weak else raw_dk
                        if not weak:
                            if dk not in opt_deps:
                                opt_deps.add(dk)
                                changed = True
                            if dk in imp_opt and dk not in cur_feats:
                                cur_feats.add(dk)
                                changed = True
                        for edge in edges_by_key.get(dk, ()):
                            if edge.package not in crates:
                                continue
                            if edge.optional and dk not in opt_deps:
                                continue
                            if ensure_crate(edge.package, edge.default_features):
                                changed = True
                            if dep_feat not in enabled[edge.package]:
                                enabled[edge.package].add(dep_feat)
                                changed = True
                    else:
                        if sub not in cur_feats:
                            cur_feats.add(sub)
                            changed = True
                        if sub in imp_opt and sub not in opt_deps:
                            opt_deps.add(sub)
                            changed = True

            for edge in c.dep_edges:
                if edge.package not in crates:
                    continue
                if edge.is_dev and pkg not in root_pkgs:
                    continue
                if not target_cfg_matches(edge.target_cfg, target_os, target_env):
                    continue
                if edge.optional and edge.dep_key not in opt_deps:
                    continue
                if ensure_crate(edge.package, edge.default_features):
                    changed = True
                for ef in edge.features:
                    if ef not in enabled[edge.package]:
                        enabled[edge.package].add(ef)
                        changed = True

    return enabled


def get_crate_targets(
    mdir: pathlib.Path, ct: dict
) -> list[tuple[str, pathlib.Path, list[str]]]:
    pkg = ct["package"]["name"]
    targets: list[tuple[str, pathlib.Path, list[str]]] = []

    if "lib" in ct:
        lpath = mdir / ct["lib"].get("path", "src/lib.rs")
        if ct["lib"].get("test", True) is not False and lpath.exists():
            targets.append(("lib", lpath, []))
    elif (mdir / "src/lib.rs").exists():
        targets.append(("lib", mdir / "src/lib.rs", []))

    seen_bin_paths: set[pathlib.Path] = set()
    for b in ct.get("bin", []):
        bname = b["name"]
        bpath = mdir / b.get("path", f"src/bin/{bname}.rs")
        seen_bin_paths.add(bpath.resolve())
        if b.get("test", True) is False:
            continue
        if bpath.exists():
            targets.append((f"bin:{bname}", bpath, b.get("required-features", [])))

    if ct["package"].get("autobins", True):
        main_rs = mdir / "src/main.rs"
        if main_rs.exists() and main_rs.resolve() not in seen_bin_paths:
            targets.append((f"bin:{pkg}", main_rs, []))
        bin_dir = mdir / "src/bin"
        if bin_dir.is_dir():
            for p in sorted(bin_dir.iterdir()):
                if (
                    p.is_file()
                    and p.suffix == ".rs"
                    and p.resolve() not in seen_bin_paths
                ):
                    targets.append((f"bin:{p.stem}", p, []))
                elif (
                    p.is_dir()
                    and (p / "main.rs").exists()
                    and (p / "main.rs").resolve() not in seen_bin_paths
                ):
                    targets.append((f"bin:{p.name}", p / "main.rs", []))

    seen_test_paths: set[pathlib.Path] = set()
    for t in ct.get("test", []):
        tname = t["name"]
        tpath = mdir / t.get("path", f"tests/{tname}.rs")
        seen_test_paths.add(tpath.resolve())
        if t.get("test", True) is False:
            continue
        if tpath.exists():
            targets.append((f"test:{tname}", tpath, t.get("required-features", [])))

    tests_dir = mdir / "tests"
    if ct["package"].get("autotests", True) and tests_dir.is_dir():
        for p in sorted(tests_dir.iterdir()):
            if (
                p.is_file()
                and p.suffix == ".rs"
                and p.resolve() not in seen_test_paths
            ):
                targets.append((f"test:{p.stem}", p, []))
            elif (
                p.is_dir()
                and (p / "main.rs").exists()
                and (p / "main.rs").resolve() not in seen_test_paths
            ):
                targets.append((f"test:{p.name}", p / "main.rs", []))

    return targets


def _extract_dep_edges(
    ct: dict, ws_deps: dict
) -> list[DepEdge]:
    edges: list[DepEdge] = []

    def add_section(tbl: dict, is_dev: bool, target_cfg: str | None) -> None:
        if not isinstance(tbl, dict):
            return
        for dep_key, spec in tbl.items():
            if isinstance(spec, str):
                edges.append(
                    DepEdge(
                        dep_key=dep_key,
                        package=dep_key,
                        features=(),
                        default_features=True,
                        optional=False,
                        is_dev=is_dev,
                        target_cfg=target_cfg,
                    )
                )
            elif isinstance(spec, dict):
                base = ws_deps.get(dep_key, {}) if spec.get("workspace") else {}
                if not isinstance(base, dict):
                    base = {}
                pkg = spec.get("package") or base.get("package") or dep_key
                base_feats = list(base.get("features", []))
                own_feats = list(spec.get("features", []))
                df = spec.get("default-features", base.get("default-features", True))
                opt = bool(spec.get("optional", False))
                edges.append(
                    DepEdge(
                        dep_key=dep_key,
                        package=pkg,
                        features=tuple(dict.fromkeys(base_feats + own_feats)),
                        default_features=bool(df),
                        optional=opt,
                        is_dev=is_dev,
                        target_cfg=target_cfg,
                    )
                )

    add_section(ct.get("dependencies", {}), False, None)
    add_section(ct.get("dev-dependencies", {}), True, None)
    for tcfg, tsec in ct.get("target", {}).items():
        if not isinstance(tsec, dict):
            continue
        add_section(tsec.get("dependencies", {}), False, tcfg)
        add_section(tsec.get("dev-dependencies", {}), True, tcfg)
    return edges


def load_shipped_crates(
    root: pathlib.Path,
) -> tuple[dict[str, CrateInfo], list[str]]:
    errs: list[str] = []
    cargo_toml = root / "Cargo.toml"
    if not cargo_toml.is_file():
        return {}, [f"missing workspace Cargo.toml at {cargo_toml}"]
    ws = tomllib.loads(cargo_toml.read_text(encoding="utf-8"))
    members = ws.get("workspace", {}).get("members", [])
    ws_deps = ws.get("workspace", {}).get("dependencies", {})
    crates: dict[str, CrateInfo] = {}
    for m in members:
        if m.startswith("tests/fakes/"):
            continue
        mdir = (root / m).resolve()
        m_toml = mdir / "Cargo.toml"
        if not m_toml.is_file():
            errs.append(f"workspace member {m} missing Cargo.toml")
            continue
        ct = tomllib.loads(m_toml.read_text(encoding="utf-8"))
        pkg = ct["package"]["name"]
        feats = ct.get("features", {})
        dep_edges = _extract_dep_edges(ct, ws_deps)
        opt_dep_keys = {e.dep_key for e in dep_edges if e.optional}
        crates[pkg] = CrateInfo(
            name=pkg,
            member_rel=m,
            dir_path=mdir,
            default_features=resolve_default_features(feats, opt_dep_keys),
            all_features=feats,
            targets=get_crate_targets(mdir, ct),
            dep_edges=dep_edges,
        )

    # Cross-check against scripts/ci/cargo-deny.sh SHIPPED list when present.
    deny_sh = root / "scripts/ci/cargo-deny.sh"
    if deny_sh.is_file():
        txt = deny_sh.read_text(encoding="utf-8")
        m_arr = re.search(r"SHIPPED=\(\n(.*?)\n\)", txt, re.S)
        if not m_arr:
            errs.append("could not parse SHIPPED=(...) in scripts/ci/cargo-deny.sh")
        else:
            for line in m_arr.group(1).splitlines():
                s = line.strip()
                if not s or s.startswith("#"):
                    continue
                q = re.match(r'^"([^"]+):([^"]+)"$', s)
                if q:
                    deny_pkg = q.group(2)
                    if deny_pkg not in crates:
                        errs.append(
                            f"scripts/ci/cargo-deny.sh SHIPPED lists {deny_pkg!r}, "
                            "which is missing from workspace shipped crates"
                        )
    return crates, errs


def parse_manifest(
    path: pathlib.Path,
) -> tuple[list[ManifestRow], list[str]]:
    errs: list[str] = []
    rows: list[ManifestRow] = []
    if not path.is_file():
        return [], [f"manifest not found: {path}"]

    seen_header = False
    for lineno, raw in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        if not raw.strip() or raw.lstrip().startswith("#"):
            continue
        cols = raw.split("\t")
        if len(cols) != len(HEADER_COLS):
            errs.append(
                f"{path.name}:{lineno}: expected {len(HEADER_COLS)} tab-separated "
                f"columns, got {len(cols)}"
            )
            continue
        if not seen_header and tuple(cols) == HEADER_COLS:
            seen_header = True
            continue
        seen_header = True
        rows.append(
            ManifestRow(
                lineno=lineno,
                crate=cols[0],
                target=cols[1],
                test_path=cols[2],
                cfg=cols[3],
                kind=cols[4],
                runner=cols[5],
                owner=cols[6],
                last_run=cols[7],
                why=cols[8],
            )
        )
    return rows, errs


def validate_cfg(cfg: str) -> list[str]:
    errs: list[str] = []
    parts = cfg.split(",")
    if not parts or any(not p for p in parts):
        return [f"empty cfg predicate in {cfg!r}"]
    if "any" in parts and len(parts) > 1:
        errs.append(f"'any' cannot be combined with other cfg predicates ({cfg!r})")
    seen: set[str] = set()
    for p in parts:
        if p in seen:
            errs.append(f"duplicate cfg predicate {p!r} in {cfg!r}")
        seen.add(p)
        if p in STATIC_CFG_TOKENS or FEATURE_RE.match(p):
            continue
        errs.append(f"invalid cfg predicate {p!r}")
    return errs


def scan_crate_ignored_tests(
    crate: CrateInfo,
) -> tuple[list[SourceTest], list[str]]:
    """Fast module-tree walk over a crate to find all #[ignore] and
    #[cfg_attr(..., ignore...)] tests, plus cross-check against raw files."""
    mdir = crate.dir_path
    ign_files: set[pathlib.Path] = set()
    path_edges: dict[pathlib.Path, list[str]] = {}
    file_cache: dict[pathlib.Path, str] = {}

    for dp, dns, fns in os.walk(mdir):
        dns[:] = sorted(
            d for d in dns if d not in ("target", "fuzz", ".git", "node_modules")
        )
        for fname in sorted(fns):
            if not fname.endswith(".rs"):
                continue
            fp = (pathlib.Path(dp) / fname).resolve()
            rel_parts = fp.relative_to(mdir).parts
            if rel_parts and rel_parts[0] in ("examples", "benches"):
                continue
            if rel_parts == ("build.rs",):
                continue
            txt = fp.read_text(encoding="utf-8", errors="replace")
            has_ign = "ignore" in txt and bool(IGN_FILE_RE.search(txt))
            if has_ign:
                ign_files.add(fp)
                file_cache[fp] = txt
            if "path" in txt and "#[" in txt:
                pms = PATH_ATTR_RE.findall(txt)
                if pms:
                    path_edges[fp] = pms
                    file_cache[fp] = txt

    if not ign_files:
        return [], []

    needed_files: set[pathlib.Path] = set(ign_files)
    needed_dirs: set[pathlib.Path] = set()

    def add_ancestors(fp: pathlib.Path) -> None:
        cur = fp.parent
        while True:
            if cur in needed_dirs:
                break
            needed_dirs.add(cur)
            if cur == mdir or cur == cur.parent:
                break
            cur = cur.parent

    for fp in needed_files:
        add_ancestors(fp)

    changed = True
    while changed:
        changed = False
        for src_fp, rels in path_edges.items():
            if src_fp in needed_files:
                continue
            for rel in rels:
                for base in (src_fp.parent, src_fp.parent / src_fp.stem):
                    cand = (base / rel).resolve()
                    if cand in needed_files or cand in needed_dirs:
                        needed_files.add(src_fp)
                        add_ancestors(src_fp)
                        changed = True
                        break
                if src_fp in needed_files:
                    break

    results: list[SourceTest] = []
    reached_ign_files: set[pathlib.Path] = set()

    def read_cached(p: pathlib.Path) -> str:
        rp = p.resolve()
        if rp not in file_cache:
            file_cache[rp] = rp.read_text(encoding="utf-8")
        return file_cache[rp]

    def walk_file(
        tname: str,
        path: pathlib.Path,
        mod_path: list[str],
        is_crate_root: bool,
        is_mod_rs: bool,
        visited: set[tuple[pathlib.Path, tuple[str, ...]]],
    ) -> None:
        if not path.exists():
            return
        rp = path.resolve()
        sub_dir_cand = (
            path.parent if (is_crate_root or is_mod_rs) else (path.parent / path.stem)
        )
        if rp not in needed_files and sub_dir_cand.resolve() not in needed_dirs:
            return
        if rp in ign_files:
            reached_ign_files.add(rp)

        raw = read_cached(rp)
        scrubbed = scrub_rust(raw, keep_strings=False)

        def walk_region(
            start: int,
            end: int,
            cur_mod_path: list[str],
            cur_dir: pathlib.Path,
            cur_is_mod_dir: bool,
        ) -> None:
            pos = start
            attrs: list[tuple[str, str, int]] = []
            while pos < end:
                m = STRUCT_RE.search(scrubbed, pos, end)
                if not m:
                    break
                tok = m.group(0)
                mstart = m.start()
                mend = m.end()
                if tok.startswith("#"):
                    is_inner = tok.startswith("#!")
                    lb = mend - 1
                    rb = find_matching_bracket(scrubbed, lb, "[", "]")
                    if not is_inner:
                        attr_txt = scrub_rust(raw[lb + 1 : rb], keep_strings=True).strip()
                        attr_no_str = scrub_rust(raw[lb + 1 : rb], keep_strings=False).strip()
                        attrs.append((attr_txt, attr_no_str, mstart))
                    pos = rb + 1
                    continue
                if tok == "{":
                    attrs = []
                    pos = find_matching_bracket(scrubbed, mstart, "{", "}") + 1
                    continue
                if tok == "[":
                    attrs = []
                    pos = find_matching_bracket(scrubbed, mstart, "[", "]") + 1
                    continue
                if tok in (";", "}", "]"):
                    attrs = []
                    pos = mend
                    continue
                if tok.startswith("mod"):
                    mname = tok.split()[1]
                    j = mend
                    while j < end and scrubbed[j].isspace():
                        j += 1
                    if j < end and scrubbed[j] in (";", "{"):
                        path_override: str | None = None
                        for atxt, _atxt_no_str, _ in attrs:
                            pm = re.match(r'^path\s*=\s*"([^"]+)"$', atxt)
                            if pm:
                                path_override = pm.group(1)
                        attrs = []
                        if scrubbed[j] == ";":
                            if path_override is not None:
                                sub_file = cur_dir / path_override
                                sub_is_mod = sub_file.name == "mod.rs"
                            else:
                                base_dir = (
                                    cur_dir if cur_is_mod_dir else (cur_dir / path.stem)
                                )
                                cand1 = base_dir / f"{mname}.rs"
                                cand2 = base_dir / mname / "mod.rs"
                                if cand1.exists():
                                    sub_file = cand1
                                    sub_is_mod = False
                                else:
                                    sub_file = cand2
                                    sub_is_mod = True
                            if sub_file.exists():
                                key = (
                                    sub_file.resolve(),
                                    tuple(cur_mod_path + [mname]),
                                )
                                if key not in visited:
                                    visited.add(key)
                                    walk_file(
                                        tname,
                                        sub_file,
                                        cur_mod_path + [mname],
                                        False,
                                        sub_is_mod,
                                        visited,
                                    )
                            pos = j + 1
                            continue
                        else:
                            rb = find_matching_bracket(scrubbed, j, "{", "}")
                            if path_override is not None:
                                sub_dir = cur_dir / path_override
                            elif cur_is_mod_dir:
                                sub_dir = cur_dir / mname
                            else:
                                sub_dir = cur_dir / path.stem / mname
                            walk_region(j + 1, rb, cur_mod_path + [mname], sub_dir, True)
                            pos = rb + 1
                            continue
                    attrs = []
                    pos = mend
                    continue
                if tok.startswith("fn"):
                    fname = tok.split()[1]
                    ign_attr: tuple[bool, int] | None = None
                    for _atxt, atxt_no_str, apos in attrs:
                        if re.match(r"^ignore\b", atxt_no_str):
                            ign_attr = (False, raw[:apos].count("\n") + 1)
                        elif re.match(r"^cfg_attr\s*\(.*\bignore\b", atxt_no_str, re.S):
                            ign_attr = (True, raw[:apos].count("\n") + 1)
                    if ign_attr is not None:
                        results.append(
                            SourceTest(
                                crate=crate.name,
                                target=tname,
                                test_path="::".join(cur_mod_path + [fname]),
                                is_cfg_attr=ign_attr[0],
                                file_path=rp,
                                lineno=ign_attr[1],
                            )
                        )
                    attrs = []
                    j = mend
                    while j < end:
                        c = scrubbed[j]
                        if c == "{":
                            j = find_matching_bracket(scrubbed, j, "{", "}") + 1
                            break
                        if c == ";":
                            j += 1
                            break
                        if c == "(":
                            j = find_matching_bracket(scrubbed, j, "(", ")") + 1
                            continue
                        if c == "[":
                            j = find_matching_bracket(scrubbed, j, "[", "]") + 1
                            continue
                        j += 1
                    pos = j
                    continue
                pos = mend

        walk_region(0, len(scrubbed), mod_path, path.parent, is_crate_root or is_mod_rs)

    for tname, tpath, _req_feats in crate.targets:
        visited: set[tuple[pathlib.Path, tuple[str, ...]]] = set()
        walk_file(tname, tpath, [], True, True, visited)

    # Cross-check: verify no unreached file actually contains a real (non-comment,
    # non-string) #[ignore] / #[cfg_attr(..., ignore...)] attribute.
    errs: list[str] = []
    for fp in sorted(ign_files - reached_ign_files):
        scrubbed = scrub_rust(read_cached(fp), keep_strings=False)
        if IGN_FILE_RE.search(scrubbed):
            rel = fp.relative_to(mdir).as_posix()
            errs.append(
                f"{crate.name}: {rel} contains #[ignore] but was not reached from "
                "any Cargo target (orphan module or unsupported mod layout)"
            )
    return results, errs


def load_script_corpus(
    root: pathlib.Path, runner_rel: str, cache: dict[str, tuple[list[str], str]]
) -> tuple[list[str], str] | None:
    """Read a script and follow one hop to a sibling/referenced helper script
    (for example node-userns-root-e2e.sh -> node-userns-root-box.sh)."""
    if runner_rel in cache:
        return cache[runner_rel]
    script_path = root / runner_rel
    if not script_path.is_file():
        return None
    texts = [script_path.read_text(encoding="utf-8", errors="replace")]
    # Follow one hop to sibling/repo .sh or .py helpers named in non-comment lines.
    seen_hops: set[pathlib.Path] = {script_path.resolve()}
    for line in texts[0].splitlines():
        if line.lstrip().startswith("#"):
            continue
        for hm in re.finditer(r"([A-Za-z0-9_./-]+\.(?:sh|py))\b", line):
            cand_raw = hm.group(1)
            for cand in (root / cand_raw, script_path.parent / cand_raw):
                if cand.is_file() and cand.resolve() not in seen_hops:
                    seen_hops.add(cand.resolve())
                    texts.append(cand.read_text(encoding="utf-8", errors="replace"))
                    break
    non_comment_lines: list[str] = []
    for t in texts:
        for ln in t.splitlines():
            if not ln.lstrip().startswith("#"):
                non_comment_lines.append(ln)
    joined = "\n".join(non_comment_lines)
    cache[runner_rel] = (non_comment_lines, joined)
    return cache[runner_rel]


def script_mentions_crate_or_target(
    row: ManifestRow, non_comment_text: str
) -> bool:
    crate = row.crate
    crate_under = crate.replace("-", "_")
    if row.target.startswith("test:"):
        tname = row.target.split(":", 1)[1]
        if re.search(rf"(?<![A-Za-z0-9_-]){re.escape(tname)}(?![A-Za-z0-9_-])", non_comment_text):
            return True
    if re.search(rf"(?<![A-Za-z0-9_-]){re.escape(crate)}(?![A-Za-z0-9_-])", non_comment_text):
        return True
    if re.search(rf"(?<![A-Za-z0-9_]){re.escape(crate_under)}(?![A-Za-z0-9_])", non_comment_text):
        return True
    # Python probes that receive the test binary via env var name the exact full test_path.
    if row.test_path in non_comment_text:
        return True
    return False


def script_runs_test(
    root: pathlib.Path,
    row: ManifestRow,
    script_cache: dict[str, tuple[list[str], str]],
    require_cargo_runner: bool = False,
) -> tuple[bool, str]:
    corpus = load_script_corpus(root, row.runner, script_cache)
    if corpus is None:
        return False, f"runner script does not exist: {row.runner}"
    lines, _raw_text = corpus

    lines = [ln for ln in lines if not ECHO_LINE_RE.match(ln)]
    text = "\n".join(lines)
    if require_cargo_runner and not CARGO_OR_RUNNER_RE.search(text):
        return (
            False,
            f"real-Postgres runner script {row.runner} does not invoke cargo or a test runner",
        )

    if not IGNORED_FLAG_RE.search(text):
        return (
            False,
            f"runner script {row.runner} has no --ignored/--include-ignored/--run-ignored invocation",
        )

    if not script_mentions_crate_or_target(row, text):
        return (
            False,
            f"runner script {row.runner} does not reference crate {row.crate!r} or target {row.target!r}",
        )

    fn_name = row.fn_name
    test_path = row.test_path

    # Check if the test is skipped via `--skip <name>` without a separate non-skip invocation.
    skip_pat = re.compile(
        rf"--skip\s+[\"']?(?:{re.escape(fn_name)}|{re.escape(test_path)})[\"']?(?:\s|$|\"|')"
    )
    has_skip = bool(skip_pat.search(text))
    # Strip `--skip <name>` clauses before checking explicit non-skip references.
    text_no_skips = skip_pat.sub("", text)

    # 1. Exact test_path or exact fn_name appears (outside --skip).
    exact_re = re.compile(
        rf"(?<![A-Za-z0-9_])(?:{re.escape(test_path)}|{re.escape(fn_name)})(?![A-Za-z0-9_])"
    )
    if exact_re.search(text_no_skips):
        return True, ""

    # 2. Shell variable template match (e.g. `agent_fence::cli_tests::fenced_${CLI}_runs_turns_on_a_real_kernel`).
    for m in re.finditer(r"\"([^\"]*\$\{?[A-Za-z_][A-Za-z0-9_]*\}?[^\"]*)\"", text_no_skips):
        tmpl = m.group(1)
        if "::" not in tmpl:
            continue
        pat = re.escape(tmpl)
        pat = re.sub(r"\\\$\\\{[A-Za-z_][A-Za-z0-9_]*\\\}", "[A-Za-z0-9_]+", pat)
        pat = re.sub(r"\\\$[A-Za-z_][A-Za-z0-9_]*", "[A-Za-z0-9_]+", pat)
        if re.fullmatch(pat, test_path):
            return True, ""

    # 3. Module/prefix filter match on cargo/nextest/test-runner lines or filter vars.
    # Extract candidate filter tokens from non-comment lines.
    # A valid filter token must either contain "::" (a module path prefix like
    # `apps::compat::pool::real_pg::`, `linux::x11::`, `ops::restore_real_pg`,
    # `compat::storage_oracle`) OR appear on a cargo/nextest/test-binary command
    # line (or NAME= / FILTER= assignment) and be a prefix/substring of test_path
    # with at least 6 chars (like `badge_root`, `x11_dir_root_`, `real_pg`, `oracle_`,
    # `real_pg_an_upgrade`, `real_pg_a_live_upgrade`, `move_real_pg`, `pitr_real_pg`).
    if not has_skip:
        for ln in lines:
            ln_clean = skip_pat.sub("", ln)
            # If a line names explicit Cargo packages (`-p`/`--package`), skip
            # it when row.crate is absent so another crate's filter cannot leak.
            line_pkgs = re.findall(
                r"(?:^|[\s(])(?:-p|--package)(?:\s+|=)[\"']?([A-Za-z0-9_-]+)[\"']?",
                ln_clean,
            )
            if line_pkgs and row.crate not in line_pkgs:
                continue
            # 3a. Any `::` module/path token that is a substring of test_path.
            for tm in re.finditer(r"[A-Za-z0-9_]+(?:::[A-Za-z0-9_]*)+", ln_clean):
                tok = tm.group(0)
                if tok in test_path:
                    return True, ""
            # 3b. Explicit filter word on a test-invocation or filter-var line.
            if (
                IGNORED_FLAG_RE.search(ln_clean)
                or re.search(r"\b(?:NAME|FILTER|drill|test)\b", ln_clean)
                or re.search(r"cargo\s+(?:test|nextest)\b", ln_clean)
            ):
                # Strip quoted display strings so prose labels cannot match,
                # include `:` in the lookaround so `a::b::c` does not split into
                # bare `b`, and require `_` so plain words never match.
                ln_unquoted = re.sub(r'"(?:\\.|[^"\\])*"|\'[^\']*\'', " ", ln_clean)
                for wm in re.finditer(
                    r"(?<![A-Za-z0-9_:/-])([A-Za-z_][A-Za-z0-9_]{5,})(?![A-Za-z0-9_:/-])",
                    ln_unquoted,
                ):
                    w = wm.group(1)
                    if "_" not in w:
                        continue
                    if w in (
                        "ignored",
                        "nocapture",
                        "locked",
                        "threads",
                        "features",
                        "testkit",
                        "nextest",
                        "profile",
                        "package",
                        "binary",
                        "target",
                        "release",
                        "timeout",
                        "default",
                    ):
                        continue
                    if w in test_path:
                        return True, ""

    # 4. Whole integration test target invocation (`test:<tname>`):
    # script invokes `--test <tname>`, `ROOT_SUITES` `"<crate> <tname>"`,
    # binary path `.../<tname>`, or `<tname>` with an ignored flag (and does
    # not unconditionally `--skip` this test).
    if row.target.startswith("test:"):
        tname = row.target.split(":", 1)[1]
        target_run_re = re.compile(
            rf"(?:--test\s+[\"']?{re.escape(tname)}[\"']?"
            rf"|[\"']{re.escape(row.crate)}\s+{re.escape(tname)}[\"']"
            rf"|/{re.escape(tname)}(?![A-Za-z0-9_-])"
            rf"|(?<![A-Za-z0-9_-]){re.escape(tname)}(?![A-Za-z0-9_-])\s+[^;\n]*--(?:ignored|include-ignored|run-ignored)"
            rf"|TEST={re.escape(tname)}\b)"
        )
        if target_run_re.search(text):
            # If the test is mentioned in `--skip`, allow ONLY if the script ALSO has
            # an unskipped full run of that binary (like node-userns-root-box.sh
            # running `job_wall_linux --ignored` when USERNS_JOBS=1).
            if not has_skip:
                return True, ""
            unskipped_re = re.compile(
                rf"(?<![A-Za-z0-9_-]){re.escape(tname)}(?![A-Za-z0-9_-])\s+--(?:ignored|include-ignored)\s*(?:$|\)|\"|'|;)"
            )
            if unskipped_re.search(text):
                return True, ""

    if has_skip:
        return (
            False,
            f"runner script {row.runner} explicitly skips {fn_name} (--skip) without an unskipped run",
        )
    return (
        False,
        f"runner script {row.runner} does not appear to invoke {test_path}",
    )


def extract_file_functions_and_consts(
    path: pathlib.Path, cache: dict[pathlib.Path, tuple[dict[str, tuple[str, bool, bool]], dict[str, str]]]
) -> tuple[dict[str, tuple[str, bool, bool]], dict[str, str]]:
    """Parse one Rust file into:
      funcs: fn_name -> (comment_scrubbed_body_with_strings, is_test, is_ignored)
      consts: CONST_NAME -> string literal value (unquoted)
    """
    rp = path.resolve()
    if rp in cache:
        return cache[rp]

    raw = rp.read_text(encoding="utf-8")
    scrubbed = scrub_rust(raw, keep_strings=False)
    no_comments = scrub_rust(raw, keep_strings=True)

    consts: dict[str, str] = {}
    for cm in re.finditer(
        r'\bconst\s+([A-Z0-9_]+)\s*:\s*&(?:\'static\s+)?str\s*=\s*"([^"]+)"\s*;',
        no_comments,
    ):
        consts[cm.group(1)] = cm.group(2)

    funcs: dict[str, tuple[str, bool, bool]] = {}

    def walk(start: int, end: int) -> None:
        pos = start
        attrs: list[str] = []
        while pos < end:
            m = STRUCT_RE.search(scrubbed, pos, end)
            if not m:
                break
            tok = m.group(0)
            mstart = m.start()
            mend = m.end()
            if tok.startswith("#"):
                is_inner = tok.startswith("#!")
                lb = mend - 1
                rb = find_matching_bracket(scrubbed, lb, "[", "]")
                if not is_inner:
                    attrs.append(no_comments[lb + 1 : rb].strip())
                pos = rb + 1
                continue
            if tok == "{":
                attrs = []
                pos = find_matching_bracket(scrubbed, mstart, "{", "}") + 1
                continue
            if tok == "[":
                attrs = []
                pos = find_matching_bracket(scrubbed, mstart, "[", "]") + 1
                continue
            if tok in (";", "}", "]"):
                attrs = []
                pos = mend
                continue
            if tok.startswith("mod"):
                j = mend
                while j < end and scrubbed[j].isspace():
                    j += 1
                attrs = []
                if j < end and scrubbed[j] == "{":
                    rb = find_matching_bracket(scrubbed, j, "{", "}")
                    walk(j + 1, rb)
                    pos = rb + 1
                elif j < end and scrubbed[j] == ";":
                    pos = j + 1
                else:
                    pos = mend
                continue
            if tok.startswith("fn"):
                fname = tok.split()[1]
                is_test = any(
                    re.match(r"^(?:[A-Za-z0-9_:]+::)?test\b", a) for a in attrs
                )
                is_ign = any(
                    re.match(r"^ignore\b", a)
                    or re.match(r"^cfg_attr\s*\(.*\bignore\b", a, re.S)
                    for a in attrs
                )
                attrs = []
                j = mend
                body_start = -1
                body_end = -1
                while j < end:
                    c = scrubbed[j]
                    if c == "{":
                        body_start = j
                        body_end = find_matching_bracket(scrubbed, j, "{", "}")
                        j = body_end + 1
                        break
                    if c == ";":
                        j += 1
                        break
                    if c == "(":
                        j = find_matching_bracket(scrubbed, j, "(", ")") + 1
                        continue
                    if c == "[":
                        j = find_matching_bracket(scrubbed, j, "[", "]") + 1
                        continue
                    j += 1
                if body_start != -1 and body_end != -1:
                    funcs[fname] = (
                        no_comments[body_start : body_end + 1],
                        is_test,
                        is_ign,
                    )
                pos = j
                continue
            pos = mend

    walk(0, len(scrubbed))
    cache[rp] = (funcs, consts)
    return funcs, consts


def verify_child_helper(
    row: ManifestRow,
    src_test: SourceTest,
    manifest_by_fn: dict[tuple[str, str, str], ManifestRow],
    fn_cache: dict[pathlib.Path, tuple[dict[str, tuple[str, bool, bool]], dict[str, str]]],
) -> tuple[bool, str]:
    parent_name = row.runner
    funcs, consts = extract_file_functions_and_consts(src_test.file_path, fn_cache)

    if parent_name not in funcs:
        return (
            False,
            f"child-helper parent {parent_name!r} not found in {src_test.file_path.name}",
        )

    parent_body, parent_is_test, parent_is_ign = funcs[parent_name]
    if not parent_is_test:
        return (
            False,
            f"child-helper parent {parent_name!r} in {src_test.file_path.name} is not a #[test] fn",
        )

    if parent_is_ign:
        parent_row = manifest_by_fn.get((row.crate, row.target, parent_name))
        if parent_row is None or parent_row.kind not in ("bench", "script"):
            return (
                False,
                f"child-helper parent {parent_name!r} is itself #[ignore] "
                "(only non-ignored parents, or manifest bench/script parents, are allowed)",
            )

    # Follow up to 2 hops of helper function calls within the same file.
    reachable_bodies: list[str] = [parent_body]
    seen_fns: set[str] = {parent_name}
    frontier = [parent_body]
    for _hop in range(2):
        next_frontier: list[str] = []
        for body in frontier:
            for call in re.finditer(r"\b([A-Za-z_][A-Za-z0-9_]*)\s*\(", body):
                callee = call.group(1)
                if callee in funcs and callee not in seen_fns:
                    seen_fns.add(callee)
                    cbody = funcs[callee][0]
                    reachable_bodies.append(cbody)
                    next_frontier.append(cbody)
        frontier = next_frontier
        if not frontier:
            break

    combined = "\n".join(reachable_bodies)

    # Check child name or test_path appears as a string literal (directly or via
    # a const &str referenced in the reachable bodies). Ignore char literals
    # like `'"'` so they never desync double-quoted string matching.
    child_fn = row.fn_name
    child_path = row.test_path
    no_chars = re.sub(
        r"(?<![A-Za-z0-9_])b?'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|[^'\n])|[^'\\\n])'",
        " ",
        combined,
    )
    string_lits = set(re.findall(r'"((?:\\[\s\S]|[^"\\])*)"', no_chars))
    for cname, cval in consts.items():
        if re.search(rf"\b{re.escape(cname)}\b", combined):
            string_lits.add(cval)

    names_child = any(
        s == child_fn or s == child_path or s.endswith(f"::{child_fn}")
        for s in string_lits
    )
    if not names_child:
        return (
            False,
            f"child-helper parent {parent_name!r} (and its helpers) does not spawn "
            f"{child_fn!r} by string name",
        )

    has_spawn_pattern = "current_exe" in combined and '"--ignored"' in combined
    if not has_spawn_pattern:
        return (
            False,
            f"child-helper parent {parent_name!r} (and its helpers) lacks "
            'self-spawn pattern (current_exe + "--ignored")',
        )

    return True, ""


def row_is_active(
    row: ManifestRow,
    target_os: str,
    target_env: str,
    is_miri: bool,
    enabled_features: set[str],
) -> bool:
    for pred in row.cfg.split(","):
        if pred == "any":
            continue
        if pred == "linux":
            if target_os != "linux":
                return False
        elif pred == "unix":
            if target_os not in ("linux", "macos"):
                return False
        elif pred == "macos":
            if target_os != "macos":
                return False
        elif pred == "windows":
            if target_os != "windows":
                return False
        elif pred == "not-linux":
            if target_os == "linux":
                return False
        elif pred == "linux-gnu":
            if target_os != "linux" or target_env != "gnu":
                return False
        elif pred == "miri":
            if not is_miri:
                return False
        else:
            fm = FEATURE_RE.match(pred)
            if fm:
                if fm.group(1) not in enabled_features:
                    return False
    return True


def is_real_pg_test(
    row: ManifestRow,
    st: SourceTest | None,
    fn_cache: dict[
        pathlib.Path, tuple[dict[str, tuple[str, bool, bool]], dict[str, str]]
    ],
) -> bool:
    """Return True when an ignored test is a real-Postgres drill/test,
    detected by test/module name (real_pg / real_move) or by real-Postgres
    environment guards in its body or #[ignore] attribute."""
    if REAL_PG_NAME_RE.search(row.test_path):
        return True
    if st is None:
        return False
    funcs, _consts = extract_file_functions_and_consts(st.file_path, fn_cache)
    entry = funcs.get(row.fn_name)
    if entry is not None and REAL_PG_ENV_RE.search(entry[0]):
        return True
    raw_lines = st.file_path.read_text(encoding="utf-8", errors="replace").splitlines()
    snippet = "\n".join(
        raw_lines[max(0, st.lineno - 2) : min(len(raw_lines), st.lineno + 3)]
    )
    if REAL_PG_ENV_RE.search(scrub_rust(snippet, keep_strings=True)):
        return True
    return False


def cmd_check_offline(args: argparse.Namespace) -> int:
    root = args.root.resolve()
    manifest_path = (
        args.manifest.resolve()
        if args.manifest
        else (root / "scripts/ci/ignored-tests.tsv")
    )
    ceiling = (
        args.unscripted_ceiling
        if args.unscripted_ceiling is not None
        else UNSCRIPTED_CEILING
    )
    real_pg_ceiling = (
        args.unscripted_real_pg_ceiling
        if args.unscripted_real_pg_ceiling is not None
        else UNSCRIPTED_REAL_PG_CEILING
    )
    today = (
        datetime.date.fromisoformat(args.today)
        if args.today
        else datetime.date.today()
    )

    crates, errs = load_shipped_crates(root)
    rows, m_errs = parse_manifest(manifest_path)
    errs.extend(m_errs)

    # Validate manifest schema, sorting, uniqueness, dates, ceiling, freshness.
    prev_key: tuple[str, str, str] | None = None
    seen_keys: set[tuple[str, str, str]] = set()
    by_key: dict[tuple[str, str, str], ManifestRow] = {}
    by_fn: dict[tuple[str, str, str], ManifestRow] = {}
    kind_counts: dict[str, int] = {k: 0 for k in VALID_KINDS}
    warnings: list[str] = []

    for row in rows:
        loc = f"{manifest_path.name}:{row.lineno}"
        if row.crate not in crates:
            errs.append(f"{loc}: unknown or non-shipped crate {row.crate!r}")
        if not TARGET_RE.match(row.target):
            errs.append(f"{loc}: invalid target {row.target!r}")
        if not TEST_PATH_RE.match(row.test_path):
            errs.append(f"{loc}: invalid test_path {row.test_path!r}")
        for ce in validate_cfg(row.cfg):
            errs.append(f"{loc}: {ce}")
        if row.kind not in VALID_KINDS:
            errs.append(f"{loc}: invalid kind {row.kind!r}")
        else:
            kind_counts[row.kind] += 1
        if not row.why.strip() or row.why.strip() == "-":
            errs.append(f"{loc}: why must be non-empty")

        if row.key in seen_keys:
            errs.append(f"{loc}: duplicate entry {row.key}")
        seen_keys.add(row.key)
        if prev_key is not None and row.key < prev_key:
            errs.append(
                f"{loc}: manifest is not sorted by (crate, target, test_path): "
                f"{row.key} came after {prev_key}"
            )
        prev_key = row.key
        by_key[row.key] = row
        by_fn[(row.crate, row.target, row.fn_name)] = row

        # Kind-specific column rules.
        if row.kind == "script":
            if row.runner == "-" or not row.runner:
                errs.append(f"{loc}: kind=script requires a script path in runner")
            if row.owner != "-" or row.last_run != "-":
                errs.append(f"{loc}: kind=script must have owner='-' and last_run='-'")
        elif row.kind == "child-helper":
            if not IDENT_RE.match(row.runner):
                errs.append(
                    f"{loc}: kind=child-helper requires a parent test fn name in runner (got {row.runner!r})"
                )
            if row.owner != "-" or row.last_run != "-":
                errs.append(
                    f"{loc}: kind=child-helper must have owner='-' and last_run='-'"
                )
        elif row.kind in ("tool", "cfg-attr"):
            if row.runner != "-" or row.owner != "-" or row.last_run != "-":
                errs.append(
                    f"{loc}: kind={row.kind} must have runner='-', owner='-', last_run='-'"
                )
            if row.kind == "cfg-attr" and row.cfg == "any":
                errs.append(
                    f"{loc}: kind=cfg-attr must name a conditional cfg predicate, not 'any'"
                )
        elif row.kind in DATED_OWNER_KINDS:
            if row.runner != "-":
                errs.append(f"{loc}: kind={row.kind} must have runner='-'")
            if row.owner == "-" or not OWNER_RE.match(row.owner):
                errs.append(
                    f"{loc}: kind={row.kind} requires a neutral owner name (got {row.owner!r})"
                )
            parsed_date: datetime.date | None = None
            if not DATE_RE.match(row.last_run):
                errs.append(
                    f"{loc}: kind={row.kind} requires YYYY-MM-DD last_run (got {row.last_run!r})"
                )
            else:
                try:
                    parsed_date = datetime.date.fromisoformat(row.last_run)
                except ValueError:
                    errs.append(
                        f"{loc}: kind={row.kind} has invalid calendar date last_run={row.last_run!r}"
                    )
            if parsed_date is not None and row.kind in FRESHNESS_KINDS:
                age = (today - parsed_date).days
                if age > STALE_DAYS:
                    warnings.append(
                        f"WARN: stale (>{STALE_DAYS}d): {row.crate} {row.target} "
                        f"{row.test_path} (kind={row.kind}, owner={row.owner}, "
                        f"last_run={row.last_run}, age={age}d)"
                    )

    unscripted_count = kind_counts["unscripted-legacy"]
    if unscripted_count > ceiling:
        errs.append(
            f"unscripted-legacy count is {unscripted_count}, above ceiling {ceiling}: "
            "new ignored tests must have a checked-in runner script, child-helper parent, "
            "or valid non-legacy classification"
        )

    # Walk source across all shipped crates.
    src_by_key: dict[tuple[str, str, str], SourceTest] = {}
    for crate in crates.values():
        found, s_errs = scan_crate_ignored_tests(crate)
        errs.extend(s_errs)
        for st in found:
            src_by_key[st.key] = st

    # Source <-> Manifest exact match.
    for key in sorted(set(src_by_key) - set(by_key)):
        st = src_by_key[key]
        rel = st.file_path.relative_to(root).as_posix()
        errs.append(
            f"unlisted ignored test in source: {st.crate} {st.target} {st.test_path} "
            f"({rel}:{st.lineno}) - add to scripts/ci/ignored-tests.tsv"
        )

    for key in sorted(set(by_key) - set(src_by_key)):
        row = by_key[key]
        errs.append(
            f"stale manifest entry ({manifest_path.name}:{row.lineno}): "
            f"{row.crate} {row.target} {row.test_path} is not #[ignore] in source"
        )

    # Verify cfg-attr, script, child-helper, and real-Postgres drills-script rules.
    script_cache: dict[str, tuple[list[str], str]] = {}
    fn_cache: dict[
        pathlib.Path, tuple[dict[str, tuple[str, bool, bool]], dict[str, str]]
    ] = {}
    unscripted_real_pg_rows: list[ManifestRow] = []
    for row in rows:
        loc = f"{manifest_path.name}:{row.lineno}"
        st = src_by_key.get(row.key)
        real_pg = is_real_pg_test(row, st, fn_cache)
        if row.kind == "cfg-attr" and st is not None and not st.is_cfg_attr:
            errs.append(
                f"{loc}: kind=cfg-attr used on unconditional #[ignore] test {row.test_path}"
            )
        if row.kind == "script" and row.runner != "-":
            ok, why = script_runs_test(
                root, row, script_cache, require_cargo_runner=real_pg
            )
            if not ok:
                errs.append(f"{loc}: {row.crate} {row.test_path}: {why}")
        if row.kind == "child-helper" and st is not None and IDENT_RE.match(row.runner):
            ok, why = verify_child_helper(row, st, by_fn, fn_cache)
            if not ok:
                errs.append(f"{loc}: {row.crate} {row.test_path}: {why}")
        if real_pg:
            if row.kind == "script":
                pass
            elif row.kind == "unscripted-legacy":
                unscripted_real_pg_rows.append(row)
            elif row.kind == "bench" and REAL_PG_BENCH_NAME_RE.search(row.fn_name):
                pass
            else:
                errs.append(
                    f"{loc}: real-Postgres test {row.crate} {row.test_path} must belong "
                    f"to a checked-in drills script (kind=script), not kind={row.kind!r}"
                )

    if len(unscripted_real_pg_rows) > real_pg_ceiling:
        names = ", ".join(f"{r.crate}::{r.test_path}" for r in unscripted_real_pg_rows)
        errs.append(
            f"unscripted real-Postgres drill count is {len(unscripted_real_pg_rows)}, "
            f"above ceiling {real_pg_ceiling}: every new ignored real-Postgres test "
            f"must belong to a checked-in drills script (kind=script) ({names})"
        )

    for w in warnings:
        print(w, file=sys.stderr)

    if errs:
        print(
            f"ignored-tests-gate: FAIL ({len(errs)} error(s)):", file=sys.stderr
        )
        for e in errs:
            print(f"  {e}", file=sys.stderr)
        return 1

    summary = ", ".join(
        f"{k}={kind_counts[k]}" for k in sorted(kind_counts) if kind_counts[k] > 0
    )
    print(
        f"ignored-tests-gate: OK ({len(crates)} shipped crates, "
        f"{len(rows)} ignored tests; {summary}; "
        f"unscripted-legacy {unscripted_count}/{ceiling}; "
        f"unscripted-real-pg {len(unscripted_real_pg_rows)}/{real_pg_ceiling}; "
        f"{len(warnings)} stale warning(s))"
    )
    return 0


def default_host_os() -> str:
    if sys.platform.startswith("linux"):
        return "linux"
    if sys.platform == "darwin":
        return "macos"
    if sys.platform in ("win32", "cygwin"):
        return "windows"
    return sys.platform


def parse_nextest_json(
    path_str: str,
) -> tuple[set[tuple[str, str, str]], set[str], list[str]]:
    if path_str == "-":
        raw = sys.stdin.read()
    else:
        p = pathlib.Path(path_str)
        if not p.is_file():
            return set(), set(), [f"nextest json file not found: {p}"]
        raw = p.read_text(encoding="utf-8")
    try:
        doc = json.loads(raw)
    except json.JSONDecodeError as e:
        return set(), set(), [f"invalid nextest json ({path_str}): {e}"]

    suites = doc.get("rust-suites")
    if not isinstance(suites, dict):
        return set(), set(), [f"nextest json missing 'rust-suites' object ({path_str})"]

    actual: set[tuple[str, str, str]] = set()
    pkgs: set[str] = set()
    for suite_id, suite in suites.items():
        pkg = suite.get("package-name")
        if not pkg:
            continue
        pkgs.add(pkg)
        kind = suite.get("kind", "")
        bname = suite.get("binary-name", "")
        if kind in ("lib", "proc-macro"):
            target = "lib"
        elif kind == "bin":
            target = f"bin:{bname}"
        elif kind == "test":
            target = f"test:{bname}"
        else:
            if "::" in suite_id:
                target = f"test:{suite_id.split('::', 1)[1]}"
            else:
                target = "lib"
        for tc_name, tc_info in (suite.get("testcases") or {}).items():
            if not isinstance(tc_info, dict):
                continue
            if tc_info.get("ignored") is not True:
                continue
            fm = tc_info.get("filter-match")
            if isinstance(fm, dict) and fm.get("status") == "mismatch":
                if fm.get("reason") not in (None, "ignored"):
                    continue
            actual.add((pkg, target, tc_name))
    return actual, pkgs, []


def parse_libtest_log(
    crate: str, log_path: pathlib.Path
) -> tuple[set[tuple[str, str]], list[str]]:
    """Parse `test <name> ... ignored` lines from a cargo test log."""
    if not log_path.is_file():
        return set(), [f"missing test log: {log_path}"]
    found: set[tuple[str, str]] = set()
    for line in log_path.read_text(encoding="utf-8", errors="replace").splitlines():
        m = LIBTEST_IGNORED_RE.match(line)
        if m:
            found.add((crate, m.group(1)))
    return found, []


def parse_extra_features(
    csv_str: str | None,
    crate_features_list: list[str] | None = None,
) -> tuple[set[str], dict[str, set[str]], list[str]]:
    global_feats: set[str] = set()
    pkg_feats: dict[str, set[str]] = {}
    errs: list[str] = []
    if csv_str:
        for raw in csv_str.split(","):
            tok = raw.strip()
            if not tok:
                continue
            if "/" in tok:
                pkg, feat = tok.split("/", 1)
                pkg_feats.setdefault(pkg, set()).add(feat)
            else:
                global_feats.add(tok)
    for item in crate_features_list or ():
        for raw in item.split(","):
            tok = raw.strip()
            if not tok:
                continue
            if ":" in tok:
                pkg, feat = tok.split(":", 1)
            elif "/" in tok:
                pkg, feat = tok.split("/", 1)
            else:
                errs.append(
                    f"--crate-features expects <crate>:<feature> (or <crate>/<feature>), got {tok!r}"
                )
                continue
            if not pkg or not feat:
                errs.append(f"invalid --crate-features entry {tok!r}")
                continue
            pkg_feats.setdefault(pkg, set()).add(feat)
    return global_feats, pkg_feats, errs


def cmd_check_compiled(args: argparse.Namespace) -> int:
    if args.gate_logs:
        return run_gate_logs_check(
            root=args.root.resolve(),
            manifest_override=args.manifest,
            logs_dir=args.gate_logs.resolve(),
            target_os=args.os or "linux",
            target_env=args.env or "gnu",
            is_miri=args.miri,
        )

    root = args.root.resolve()
    manifest_path = (
        args.manifest.resolve()
        if args.manifest
        else (root / "scripts/ci/ignored-tests.tsv")
    )
    target_os = args.os or default_host_os()
    target_env = args.env if args.env is not None else ("gnu" if target_os == "linux" else "")
    global_feats, pkg_feats, f_errs = parse_extra_features(
        args.features, args.crate_features
    )
    if f_errs:
        for e in f_errs:
            print(f"ignored-tests-gate: {e}", file=sys.stderr)
        return 2

    crates, errs = load_shipped_crates(root)
    rows, m_errs = parse_manifest(manifest_path)
    errs.extend(m_errs)
    if errs:
        for e in errs:
            print(f"ignored-tests-gate: {e}", file=sys.stderr)
        return 1

    if args.nextest_json:
        actual, seen_pkgs, n_errs = parse_nextest_json(args.nextest_json)
        if n_errs:
            for e in n_errs:
                print(f"ignored-tests-gate: {e}", file=sys.stderr)
            return 1

        if args.workspace:
            active_pkgs = set(crates.keys())
        elif args.packages:
            req_pkgs = {p.strip() for p in args.packages.split(",") if p.strip()}
            unknown = sorted(req_pkgs - set(crates.keys()))
            if unknown:
                print(
                    "ignored-tests-gate check-compiled: unknown or non-shipped "
                    f"package(s) in --packages: {', '.join(unknown)}",
                    file=sys.stderr,
                )
                return 2
            active_pkgs = req_pkgs
        else:
            active_pkgs = set(seen_pkgs)
        if args.exclude_packages:
            exc_pkgs = {p.strip() for p in args.exclude_packages.split(",") if p.strip()}
            unknown_exc = sorted(exc_pkgs - set(crates.keys()))
            if unknown_exc:
                print(
                    "ignored-tests-gate check-compiled: unknown or non-shipped "
                    f"package(s) in --exclude-packages: {', '.join(unknown_exc)}",
                    file=sys.stderr,
                )
                return 2
            active_pkgs -= exc_pkgs
        # Restrict actual to active shipped packages.
        active_pkgs &= set(crates.keys())
        if not active_pkgs:
            print(
                "ignored-tests-gate check-compiled: empty package scope "
                "(no shipped packages matched)",
                file=sys.stderr,
            )
            return 1
        actual_scoped = {t for t in actual if t[0] in active_pkgs}

        unified_feats = unify_workspace_features(
            crates=crates,
            root_pkgs=active_pkgs,
            target_os=target_os,
            target_env=target_env,
            global_feats=global_feats,
            pkg_feats=pkg_feats,
            no_default=args.no_default_features,
        )

        expected: set[tuple[str, str, str]] = set()
        for row in rows:
            if row.crate not in active_pkgs:
                continue
            enabled = unified_feats.get(row.crate, set())
            if row_is_active(row, target_os, target_env, args.miri, enabled):
                expected.add(row.key)

        unlisted = sorted(actual_scoped - expected)
        stale = sorted(expected - actual_scoped)
        if unlisted or stale:
            print("ignored-tests-gate check-compiled: FAIL", file=sys.stderr)
            if unlisted:
                print(
                    f"  unlisted compiled ignored test(s) ({len(unlisted)}):",
                    file=sys.stderr,
                )
                for c, t, tp in unlisted:
                    print(f"    {c}\t{t}\t{tp}", file=sys.stderr)
            if stale:
                print(
                    f"  stale manifest row(s) not ignored in compiled output ({len(stale)}):",
                    file=sys.stderr,
                )
                for c, t, tp in stale:
                    print(f"    {c}\t{t}\t{tp}", file=sys.stderr)
            return 1

        print(
            f"ignored-tests-gate check-compiled: OK ({len(active_pkgs)} package(s), "
            f"{len(actual_scoped)} compiled ignored test(s) match manifest on {target_os})"
        )
        return 0

    if args.libtest_list:
        actual_pairs: set[tuple[str, str]] = set()
        active_pkgs: set[str] = set()
        for spec in args.libtest_list:
            if ":" not in spec:
                print(
                    f"ignored-tests-gate: --libtest-list expects <crate>:<path>, got {spec!r}",
                    file=sys.stderr,
                )
                return 2
            pkg, lpath = spec.split(":", 1)
            if pkg not in crates:
                print(
                    "ignored-tests-gate check-compiled: unknown or non-shipped "
                    f"package in --libtest-list: {pkg!r}",
                    file=sys.stderr,
                )
                return 2
            active_pkgs.add(pkg)
            found, l_errs = parse_libtest_log(pkg, pathlib.Path(lpath))
            if l_errs:
                for e in l_errs:
                    print(f"ignored-tests-gate: {e}", file=sys.stderr)
                return 1
            actual_pairs |= found

        expected_pairs: set[tuple[str, str]] = set()
        for row in rows:
            if row.crate not in active_pkgs or row.crate not in crates:
                continue
            enabled = expand_crate_features(
                crates[row.crate],
                global_feats | pkg_feats.get(row.crate, set()),
                args.no_default_features,
            )
            if row_is_active(row, target_os, target_env, args.miri, enabled):
                expected_pairs.add((row.crate, row.test_path))

        unlisted = sorted(actual_pairs - expected_pairs)
        stale = sorted(expected_pairs - actual_pairs)
        if unlisted or stale:
            print("ignored-tests-gate check-compiled: FAIL", file=sys.stderr)
            if unlisted:
                print(
                    f"  unlisted ignored test(s) ({len(unlisted)}):", file=sys.stderr
                )
                for c, tp in unlisted:
                    print(f"    {c}\t{tp}", file=sys.stderr)
            if stale:
                print(f"  stale manifest row(s) ({len(stale)}):", file=sys.stderr)
                for c, tp in stale:
                    print(f"    {c}\t{tp}", file=sys.stderr)
            return 1

        print(
            f"ignored-tests-gate check-compiled: OK ({len(active_pkgs)} package(s), "
            f"{len(actual_pairs)} ignored test(s) match manifest on {target_os})"
        )
        return 0

    print(
        "ignored-tests-gate check-compiled: pass one of --nextest-json, "
        "--libtest-list, or --gate-logs",
        file=sys.stderr,
    )
    return 2


def run_gate_logs_check(
    root: pathlib.Path,
    manifest_override: pathlib.Path | None,
    logs_dir: pathlib.Path,
    target_os: str,
    target_env: str,
    is_miri: bool,
) -> int:
    """Verify scripts/test-gate-linux.sh's 4 logs against scripts/ci/ignored-tests.tsv:
      - k2-core.log (all targets)
      - k2-sql.log (all targets)
      - k2-daemon.log (lib + bins)
      - k2-daemon-integration-ignored.log (nextest oneline for k2-daemon test:* targets)
    """
    manifest_path = (
        manifest_override.resolve()
        if manifest_override
        else (root / "scripts/ci/ignored-tests.tsv")
    )
    crates, errs = load_shipped_crates(root)
    rows, m_errs = parse_manifest(manifest_path)
    errs.extend(m_errs)
    if errs:
        for e in errs:
            print(f"ignored-tests-gate: {e}", file=sys.stderr)
        return 1

    req_logs = (
        ("k2-core", logs_dir / "k2-core.log"),
        ("k2-sql", logs_dir / "k2-sql.log"),
        ("k2-daemon", logs_dir / "k2-daemon.log"),
        ("k2-daemon-int", logs_dir / "k2-daemon-integration-ignored.log"),
    )
    missing_logs = [str(p) for _, p in req_logs if not p.is_file()]
    if missing_logs:
        print("ignored-tests-gate check-gate-logs: FAIL - missing required log(s):", file=sys.stderr)
        for p in missing_logs:
            print(f"  {p}", file=sys.stderr)
        return 1

    # Actual sets:
    # For libtest logs (k2-core, k2-sql, k2-daemon lib/bins): (crate, test_path)
    # For k2-daemon integration nextest oneline: (crate, target, test_path)
    actual_libtest: set[tuple[str, str]] = set()
    for pkg, lpath in req_logs[:3]:
        found, l_errs = parse_libtest_log(pkg, lpath)
        if l_errs:
            for e in l_errs:
                print(f"ignored-tests-gate: {e}", file=sys.stderr)
            return 1
        actual_libtest |= found

    actual_int: set[tuple[str, str, str]] = set()
    int_log = req_logs[3][1]
    for line in int_log.read_text(encoding="utf-8", errors="replace").splitlines():
        m = re.match(r"^k2-daemon::(\S+)\s+(\S+)\s*$", line)
        if m:
            actual_int.add(("k2-daemon", f"test:{m.group(1)}", m.group(2)))

    expected_libtest: set[tuple[str, str]] = set()
    expected_int: set[tuple[str, str, str]] = set()
    gate_pkgs = {"k2-core", "k2-sql", "k2-daemon"}
    for row in rows:
        if row.crate not in gate_pkgs or row.crate not in crates:
            continue
        enabled = expand_crate_features(crates[row.crate], set(), False)
        if not row_is_active(row, target_os, target_env, is_miri, enabled):
            continue
        if row.crate == "k2-daemon" and row.target.startswith("test:"):
            expected_int.add(row.key)
        else:
            expected_libtest.add((row.crate, row.test_path))

    all_actual_print = sorted(
        {f"{c} {tp}" for c, tp in actual_libtest}
        | {f"{c} {t} {tp}" for c, t, tp in actual_int}
    )
    if all_actual_print:
        for line in all_actual_print:
            print(line)
    else:
        print("(none)")

    unlisted_lt = sorted(actual_libtest - expected_libtest)
    unlisted_int = sorted(actual_int - expected_int)
    stale_lt = sorted(expected_libtest - actual_libtest)
    stale_int = sorted(expected_int - actual_int)

    if unlisted_lt or unlisted_int or stale_lt or stale_int:
        if unlisted_lt or unlisted_int:
            print("\n== ignored but NOT in manifest ==", file=sys.stderr)
            for c, tp in unlisted_lt:
                print(f"  {c}\t{tp}", file=sys.stderr)
            for c, t, tp in unlisted_int:
                print(f"  {c}\t{t}\t{tp}", file=sys.stderr)
        if stale_lt or stale_int:
            print("\n== in manifest but NOT ignored (stale) ==", file=sys.stderr)
            for c, tp in stale_lt:
                print(f"  {c}\t{tp}", file=sys.stderr)
            for c, t, tp in stale_int:
                print(f"  {c}\t{t}\t{tp}", file=sys.stderr)
        return 1

    total = len(actual_libtest) + len(actual_int)
    print(
        f"ignored-tests-gate check-gate-logs: OK ({total} ignored tests match manifest)"
    )
    return 0


def cmd_check_gate_logs(args: argparse.Namespace) -> int:
    return run_gate_logs_check(
        root=args.root.resolve(),
        manifest_override=args.manifest,
        logs_dir=args.logs.resolve(),
        target_os=args.os or "linux",
        target_env=args.env or "gnu",
        is_miri=args.miri,
    )


def build_parser() -> argparse.ArgumentParser:
    default_root = pathlib.Path(__file__).resolve().parents[2]
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    sub = ap.add_subparsers(dest="cmd", required=True)

    p_off = sub.add_parser(
        "check-offline",
        help="validate manifest, source walk, scripts, child helpers, ceiling, freshness",
    )
    p_off.add_argument("--root", type=pathlib.Path, default=default_root)
    p_off.add_argument("--manifest", type=pathlib.Path, default=None)
    p_off.add_argument("--today", type=str, default=None, help="YYYY-MM-DD override")
    p_off.add_argument("--unscripted-ceiling", type=int, default=None)
    p_off.add_argument("--unscripted-real-pg-ceiling", type=int, default=None)
    p_off.set_defaults(func=cmd_check_offline)

    p_cmp = sub.add_parser(
        "check-compiled",
        help="compare compiled ignored test output against active manifest rows",
    )
    p_cmp.add_argument("--root", type=pathlib.Path, default=default_root)
    p_cmp.add_argument("--manifest", type=pathlib.Path, default=None)
    p_cmp.add_argument("--nextest-json", type=str, default=None)
    p_cmp.add_argument("--libtest-list", action="append", default=[])
    p_cmp.add_argument("--gate-logs", type=pathlib.Path, default=None)
    p_cmp.add_argument("--os", type=str, default=None, choices=("linux", "macos", "windows"))
    p_cmp.add_argument("--env", type=str, default=None)
    p_cmp.add_argument("--miri", action="store_true", default=False)
    p_cmp.add_argument("--features", type=str, default=None)
    p_cmp.add_argument(
        "--crate-features",
        action="append",
        default=[],
        help="per-crate extra features as <crate>:<feature> (repeatable, comma-separated)",
    )
    p_cmp.add_argument("--no-default-features", action="store_true", default=False)
    p_cmp.add_argument(
        "--packages",
        "--crates",
        dest="packages",
        type=str,
        default=None,
    )
    p_cmp.add_argument("--exclude-packages", type=str, default=None)
    p_cmp.add_argument(
        "--workspace",
        action="store_true",
        default=False,
        help="check all shipped workspace crates (minus --exclude-packages) with workspace feature unification",
    )
    p_cmp.set_defaults(func=cmd_check_compiled)

    p_gate = sub.add_parser(
        "check-gate-logs",
        help="verify scripts/test-gate-linux.sh log directory against manifest",
    )
    p_gate.add_argument("--root", type=pathlib.Path, default=default_root)
    p_gate.add_argument("--manifest", type=pathlib.Path, default=None)
    p_gate.add_argument("--logs", type=pathlib.Path, required=True)
    p_gate.add_argument("--os", type=str, default="linux", choices=("linux", "macos", "windows"))
    p_gate.add_argument("--env", type=str, default="gnu")
    p_gate.add_argument("--miri", action="store_true", default=False)
    p_gate.set_defaults(func=cmd_check_gate_logs)

    return ap


def main(argv: list[str]) -> int:
    ap = build_parser()
    args = ap.parse_args(argv)
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
