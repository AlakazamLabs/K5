"""_rust_scan.py: shared zero-cargo Rust workspace and source scanning helpers.

Used by scripts/ci/ignored-tests-gate.py and scripts/ci/test-coverage-gate.py.
Reads files directly on disk with zero git or cargo calls so compute nodes work.
"""

from __future__ import annotations

import dataclasses
import pathlib
import re
import tomllib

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

PATH_ATTR_RE = re.compile(r'#\s*\[\s*path\s*=\s*"([^"]+)"\s*\]')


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


def _blank_match(m: re.Match[str]) -> str:
    s = m.group(0)
    if "\n" not in s:
        return " " * len(s)
    nl = s.count("\n")
    return "\n" * nl + " " * (len(s) - nl)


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

    return SCRUB_RE.sub(_blank_match, raw)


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
        return target_os in ("linux", "macos", "ios", "android")
    if s == "windows":
        return target_os == "windows"
    m_os = re.match(r'^target_os\s*=\s*"([^"]+)"$', s)
    if m_os:
        return target_os == m_os.group(1)
    m_fam = re.match(r'^target_family\s*=\s*"([^"]+)"$', s)
    if m_fam:
        fam = m_fam.group(1)
        if fam == "unix":
            return target_os in ("linux", "macos", "ios", "android")
        if fam == "windows":
            return target_os == "windows"
        return False
    m_ven = re.match(r'^target_vendor\s*=\s*"([^"]+)"$', s)
    if m_ven:
        ven = m_ven.group(1)
        if ven == "apple":
            return target_os in ("macos", "ios")
        if ven == "pc":
            return target_os == "windows"
        return target_os == "linux"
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
        if "path" in b:
            bpath = mdir / b["path"]
        else:
            cand_rs = mdir / f"src/bin/{bname}.rs"
            cand_main = mdir / f"src/bin/{bname}/main.rs"
            if cand_rs.exists():
                bpath = cand_rs
            elif cand_main.exists():
                bpath = cand_main
            elif bname == pkg and (mdir / "src/main.rs").exists():
                bpath = mdir / "src/main.rs"
            else:
                bpath = cand_rs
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
        if "path" in t:
            tpath = mdir / t["path"]
        else:
            cand_rs = mdir / f"tests/{tname}.rs"
            cand_main = mdir / f"tests/{tname}/main.rs"
            tpath = cand_rs if cand_rs.exists() else cand_main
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
