#!/usr/bin/env python3
"""test-coverage-gate.py: four-axis offline test-coverage manifest gate.

Enforces complete accounting across four coverage dimensions:
  1. Shipped workspace crates (scripts/ci/test-coverage-crates.tsv):
     every shipped crate has a checked-in test call or an explicit tracked row.
  2. Non-default Cargo feature-gated Rust tests (scripts/ci/test-coverage-gated.tsv,
     axis=feature): every non-default (crate, feature) test group has a verified
     runner covering all of its test targets, or an explicit tracked row.
  3. Non-Linux OS-only Rust tests (scripts/ci/test-coverage-gated.tsv, axis=os):
     every non-Linux (crate, os) test group has a verified OS-aligned runner
     covering all of its test targets, or an explicit tracked row.
  4. Executable tests/cli/*.sh suites (scripts/ci/test-coverage-cli.tsv):
     every _*.sh helper must be transitively sourced from an active runner, and
     every suite outside checks.sh and scripts/cli-parity.sh must have an active
     runner or an explicit tracked row.

Reads files directly on disk with zero git or cargo calls so compute nodes work.
"""

from __future__ import annotations

import argparse
import dataclasses
import datetime
import json
import os
import pathlib
import re
import shlex
import sys

_SCRIPT_DIR = str(pathlib.Path(__file__).resolve().parent)
if _SCRIPT_DIR not in sys.path:
    sys.path.insert(0, _SCRIPT_DIR)

from _rust_scan import (  # noqa: E402
    PATH_ATTR_RE,
    CrateInfo,
    _split_cfg_args,
    expand_crate_features,
    find_matching_bracket,
    load_shipped_crates,
    scrub_rust,
    unify_workspace_features,
)

# Ratcheting ceilings (exact baseline counts; burn down to 0).
UNTESTED_CRATES_CEILING = 11
PARTIAL_CRATES_CEILING = 4
DESKTOP_ONLY_CEILING = 4

UNRUN_FEATURE_GROUPS_CEILING = 8
MANUAL_FEATURE_CEILING = 5

UNRUN_OS_GROUPS_CEILING = 17  # rc.3 assembly: +1 k5c windows until a Windows runner exists
MANUAL_OS_CEILING = 7

UNSTARTED_CLI_CEILING = 50
MANUAL_CLI_CEILING = 6

# Warn loudly when a dated non-CI entry has not been verified within STALE_DAYS.
STALE_DAYS = 60

CRATES_HEADER = ("crate", "status", "runner", "owner", "last_verified", "why")
GATED_HEADER = (
    "axis",
    "crate",
    "selector",
    "status",
    "runner",
    "owner",
    "last_verified",
    "why",
)
CLI_HEADER = ("script", "status", "runner", "owner", "last_verified", "why")

CRATE_VALID_STATUSES = {
    "ci",
    "ci+script",
    "script",
    "desktop-only",
    "partial-legacy",
    "untested-legacy",
}
CRATE_DATED_STATUSES = {"desktop-only", "partial-legacy", "untested-legacy"}

GATED_VALID_AXES = {"feature", "os"}
GATED_VALID_STATUSES = {"ci", "script", "manual-hw", "manual-tool", "unrun-legacy"}
GATED_DATED_STATUSES = {"manual-hw", "manual-tool", "unrun-legacy"}
VALID_OS_SELECTORS = {
    "macos",
    "windows",
    "apple",
    "ios",
    "android",
    "not-linux",
    "unix-non-linux",
}

CLI_VALID_STATUSES = {"script", "manual-box", "unstarted-legacy"}
CLI_DATED_STATUSES = {"manual-box", "unstarted-legacy"}

OWNER_RE = re.compile(r"^[a-z0-9][a-z0-9_-]*$")
DATE_RE = re.compile(r"^\d{4}-\d{2}-\d{2}$")

# Pass 1 regex for files that may contain feature-gated or non-Linux OS cfg attrs.
PASS1_CFG_RE = re.compile(
    r'#!?\[\s*(?:cfg|cfg_attr)\s*\([^\]\n]*(?:feature\s*=|target_os\s*=\s*"(?!linux")|target_vendor|target_family\s*=\s*"windows"|\bwindows\b|\bnot\s*\([^\]\n]*(?:unix|target_os\s*=\s*"linux"|target_family\s*=\s*"unix"|feature\s*=))',
)
# Multiline fallback when a file has `cfg` + a gating keyword split across lines.
PASS1_CFG_MULTI_RE = re.compile(
    r'#!?\[\s*(?:cfg|cfg_attr)\s*\([^\]\[]{0,240}(?:feature\s*=|target_os\s*=\s*"(?!linux")|target_vendor|target_family\s*=\s*"windows"|\bwindows\b|\bnot\s*\([^\]\[]{0,120}(?:unix|target_os\s*=\s*"linux"|target_family\s*=\s*"unix"|feature\s*=))',
    re.S,
)
PASS1_MULTI_HINTS = (
    "feature",
    "target_os",
    "target_vendor",
    "target_family",
    "windows",
    "not(",
    "not (",
)
RUNNER_LINE_HINTS = (
    "cargo",
    "clean_cargo",
    "one_run",
    "standalone-check.sh",
    "drill ",
)
RUNNER_FILE_HINT_RE = re.compile(
    r"(?m)^[ \t]*(?!#)[^\n]*\b(?:cargo\s+(?:test|nextest)|clean_cargo|one_run|standalone-check\.sh|drill\s)"
)
TOK_RE = re.compile(
    r"\#!?\[|[\{\};]|\b(?:mod|fn|struct|enum|trait|impl|type|const|static|use|extern|macro_rules)\b"
)

# Scripts excluded from cargo test runner discovery (command printers, synthetic
# standalone workspaces, and packaging/garden self-tests with stub cargo).
EXCLUDED_RUNNER_PATHS = {
    "scripts/ci/affected-targets.sh",
    "scripts/kessel/standalone-check.sh",
}
EXCLUDED_RUNNER_PREFIXES = (
    "tests/packaging/",
    "tests/garden/",
)

# Flags that may follow `--` in `cargo test ... -- ...` without narrowing which
# test names run. (`--skip` is deliberately NOT here: it excludes tests.)
LIBTEST_NON_FILTER_FLAGS = {
    "--ignored",
    "--include-ignored",
    "--nocapture",
    "--show-output",
    "--exact",
    "--quiet",
    "-q",
    "--color",
    "--format",
    "--report-time",
    "--ensure-time",
    "--shuffle",
    "--no-capture",
}

# Known non-filter shell option arrays that may appear positionally in cargo calls.
NON_FILTER_SHELL_VARS = {
    "shard_args",
    "THREAD_ARGS",
    "NEXTEST_THREAD_ARGS",
}

ENV_ASSIGN_TOK_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*=")
REDIR_TOK_RE = re.compile(r"^(?:\d*>>?|\d*<&|\d*>&|\d*<|&>>?)(?:.*)?$")
SHELL_ASSIGN_RE = re.compile(
    r'^(?:(?:local|export|readonly)\s+)*([A-Za-z_][A-Za-z0-9_]*)=(?:"([^"]*)"|\'([^\']*)\'|(\S+))$'
)
SHELL_FUNC_START_RE = re.compile(
    r"^(?:function\s+[A-Za-z_][A-Za-z0-9_]*|[A-Za-z_][A-Za-z0-9_]*\s*\(\))\s*\{"
)
CASE_INLINE_RE = re.compile(r"^case\s+\S+\s+in\s+([A-Za-z0-9_|*-]+)\)\s*(.*)$")
CASE_ARM_RE = re.compile(r"^([A-Za-z0-9_|*-]+)\)\s*(.*)$")
HEREDOC_START_RE = re.compile(
    r"<<(-?)\s*(?:'([^']+)'|\"([^\"]+)\"|\\([A-Za-z_][A-Za-z0-9_]*)|([A-Za-z_][A-Za-z0-9_]*))"
)


@dataclasses.dataclass(frozen=True)
class CrateRow:
    lineno: int
    crate: str
    status: str
    runner: str
    owner: str
    last_verified: str
    why: str


@dataclasses.dataclass(frozen=True)
class GatedRow:
    lineno: int
    axis: str
    crate: str
    selector: str
    status: str
    runner: str
    owner: str
    last_verified: str
    why: str

    @property
    def key(self) -> tuple[str, str, str]:
        return (self.axis, self.crate, self.selector)


@dataclasses.dataclass(frozen=True)
class CliRow:
    lineno: int
    script: str
    status: str
    runner: str
    owner: str
    last_verified: str
    why: str


@dataclasses.dataclass
class GatedGroup:
    axis: str
    crate: str
    selector: str
    test_count: int = 0
    targets: set[str] = dataclasses.field(default_factory=set)
    test_paths: set[str] = dataclasses.field(default_factory=set)
    sample_file: str = ""


@dataclasses.dataclass(frozen=True)
class CargoInvocation:
    script: str
    lineno: int
    packages: frozenset[str]
    excludes: frozenset[str]
    is_workspace: bool
    features: frozenset[str]
    all_features: bool
    no_default_features: bool
    all_targets: bool
    targets: frozenset[str]
    is_doc_only: bool
    is_ignored_only: bool
    has_name_filter: bool
    has_nextest_expr: bool
    nextest_expr: str
    runner_os: frozenset[str]


def strip_shell_comment(line: str) -> str:
    """Strip unquoted `# ...` shell/YAML comments while keeping `${#var}` intact."""
    in_sq = False
    in_dq = False
    escaped = False
    for i, ch in enumerate(line):
        if escaped:
            escaped = False
            continue
        if ch == "\\" and not in_sq:
            escaped = True
            continue
        if ch == "'" and not in_dq:
            in_sq = not in_sq
            continue
        if ch == '"' and not in_sq:
            in_dq = not in_dq
            continue
        if ch == "#" and not in_sq and not in_dq:
            if i == 0 or line[i - 1] in (" ", "\t", ";", "|", "&", "("):
                return line[:i]
    return line


def _find_heredocs_on_line(line: str) -> list[tuple[str, bool]]:
    """Find unquoted heredoc delimiters (delim, strip_tabs) introduced on a line."""
    found: list[tuple[str, bool]] = []
    in_sq = False
    in_dq = False
    escaped = False
    i = 0
    n = len(line)
    while i < n:
        ch = line[i]
        if escaped:
            escaped = False
            i += 1
            continue
        if ch == "\\" and not in_sq:
            escaped = True
            i += 1
            continue
        if ch == "'" and not in_dq:
            in_sq = not in_sq
            i += 1
            continue
        if ch == '"' and not in_sq:
            in_dq = not in_dq
            i += 1
            continue
        if not in_sq and not in_dq and ch == "<" and i + 1 < n and line[i + 1] == "<":
            if i + 2 < n and line[i + 2] == "<":
                # Here-string `<<<`: skip.
                i += 3
                continue
            m = HEREDOC_START_RE.match(line, i)
            if m:
                strip_tabs = bool(m.group(1))
                delim = m.group(2) or m.group(3) or m.group(4) or m.group(5)
                found.append((delim, strip_tabs))
                i = m.end()
                continue
        i += 1
    return found


def logical_shell_lines(raw: str) -> list[tuple[int, str]]:
    """Return (start_lineno, command_line) pairs with comments stripped,
    heredoc bodies skipped, and backslash line continuations joined."""
    out: list[tuple[int, str]] = []
    buf: list[str] = []
    start_ln = 0
    pending_heredocs: list[tuple[str, bool]] = []
    for lineno, raw_line in enumerate(raw.splitlines(), 1):
        if pending_heredocs:
            delim, strip_tabs = pending_heredocs[0]
            candidate = raw_line.lstrip("\t") if strip_tabs else raw_line
            if candidate == delim:
                pending_heredocs.pop(0)
            continue
        stripped = strip_shell_comment(raw_line).rstrip()
        if not buf:
            if not stripped.strip():
                continue
            start_ln = lineno
        if "<<" in stripped:
            pending_heredocs.extend(_find_heredocs_on_line(stripped))
        if stripped.endswith("\\"):
            buf.append(stripped[:-1] + " ")
        else:
            buf.append(stripped)
            joined = "".join(buf).strip()
            if joined:
                out.append((start_ln, joined))
            buf = []
    if buf:
        joined = "".join(buf).strip()
        if joined:
            out.append((start_ln, joined))
    return out


def _split_shell_segments(line: str) -> list[str]:
    """Split a command line on unquoted `&&`, `||`, `;`, `|`."""
    segs: list[str] = []
    cur: list[str] = []
    in_sq = False
    in_dq = False
    escaped = False
    i = 0
    n = len(line)
    while i < n:
        ch = line[i]
        if escaped:
            cur.append(ch)
            escaped = False
            i += 1
            continue
        if ch == "\\" and not in_sq:
            cur.append(ch)
            escaped = True
            i += 1
            continue
        if ch == "'" and not in_dq:
            in_sq = not in_sq
            cur.append(ch)
            i += 1
            continue
        if ch == '"' and not in_sq:
            in_dq = not in_dq
            cur.append(ch)
            i += 1
            continue
        if not in_sq and not in_dq:
            if ch in (";", "|", "&"):
                # Do not split on `&` inside shell redirections (`2>&1`, `>&2`, `<&0`, `&>/dev/null`).
                if ch == "&":
                    prev_ch = line[i - 1] if i > 0 else ""
                    next_ch = line[i + 1] if i + 1 < n else ""
                    if prev_ch in (">", "<") or next_ch == ">":
                        cur.append(ch)
                        i += 1
                        continue
                if ch in ("|", "&") and i + 1 < n and line[i + 1] == ch:
                    i += 2
                else:
                    i += 1
                seg = "".join(cur).strip()
                if seg:
                    segs.append(seg)
                cur = []
                continue
        cur.append(ch)
        i += 1
    seg = "".join(cur).strip()
    if seg:
        segs.append(seg)
    return segs


def _tokenize_shell(seg: str) -> list[str]:
    try:
        return shlex.split(seg, comments=False, posix=True)
    except ValueError:
        return seg.split()


def _infer_script_base_os(
    rel: str, raw: str, lines: list[tuple[int, str]]
) -> frozenset[str]:
    """Determine the default target OS(es) of a runner script from its path,
    explicit header comment directive, or non-comment OS guard."""
    low = rel.lower()
    if low.endswith((".ps1", ".bat", ".cmd")) or "windows" in low or "/win-" in low:
        return frozenset({"windows"})
    if (
        rel == "scripts/ci/mac-tests.sh"
        or "-mac-" in low
        or "-macos" in low
        or "macos-" in low
        or "/mac-" in low
        or "run-mac" in low
    ):
        return frozenset({"macos"})
    # Explicit header comment directive (first 10 lines only).
    for raw_line in raw.splitlines()[:10]:
        m_dir = re.match(r"^\s*#\s*os:\s*(macos|windows)\s*$", raw_line, re.I)
        if m_dir:
            return frozenset({m_dir.group(1).lower()})
    # Non-comment positive macOS assertion (exits when not Darwin).
    for _, line in lines:
        if "Darwin" not in line:
            continue
        if re.search(
            r'\[\s*"?\$\(uname -s\)"?\s*=\s*"?Darwin"?\s*\]\s*\|\|'
            r'|\[\s*"?\$\(uname -s\)"?\s*!=\s*"?Darwin"?\s*\]\s*&&',
            line,
        ):
            return frozenset({"macos"})
    return frozenset({"linux"})


def _case_arm_os(arm_label: str) -> frozenset[str] | None:
    low = arm_label.lower()
    if low in ("macos", "mac-live", "macos-daemon", "darwin"):
        return frozenset({"macos"})
    if low in ("windows", "win"):
        return frozenset({"windows"})
    if low in ("linux", "linux-unit", "xvfb", "vdesktop", "x11", "live"):
        return frozenset({"linux"})
    return None


def _advance_to_command(tokens: list[str]) -> int:
    """Advance past leading shell keywords, VAR=val assignments, and explicit
    execution wrappers to the index of the actual command being run."""
    idx = 0
    n = len(tokens)
    while idx < n:
        tok = tokens[idx]
        if tok in ("if", "elif", "then", "else", "do", "!", "exec", "command", "time"):
            idx += 1
            continue
        if ENV_ASSIGN_TOK_RE.match(tok):
            idx += 1
            continue
        if tok == "env":
            idx += 1
            while idx < n:
                t = tokens[idx]
                if t == "--":
                    idx += 1
                    break
                if t in ("-u", "-C", "--unset", "--chdir") and idx + 1 < n:
                    idx += 2
                elif t.startswith("-") or ENV_ASSIGN_TOK_RE.match(t):
                    idx += 1
                else:
                    break
            continue
        if tok == "timeout":
            idx += 1
            while idx < n and tokens[idx].startswith("-"):
                if tokens[idx] in ("-k", "-s", "--kill-after", "--signal") and idx + 1 < n:
                    idx += 2
                else:
                    idx += 1
            if idx < n:
                idx += 1  # duration argument
            continue
        if tok in ("xvfb-run", "dbus-run-session", "nice", "ionice"):
            idx += 1
            while idx < n:
                t = tokens[idx]
                if t == "--":
                    idx += 1
                    break
                if t in ("-s", "-n", "-f", "-e", "-c", "-p") and idx + 1 < n:
                    idx += 2
                elif t.startswith("-"):
                    idx += 1
                else:
                    break
            continue
        if tok in ("test_env", "live_env"):
            idx += 1
            while idx < n and ENV_ASSIGN_TOK_RE.match(tokens[idx]):
                idx += 1
            continue
        if tok in ("step", "run", "run_step") and idx + 1 < n:
            idx += 2  # wrapper + description label
            continue
        break
    return idx


def _extract_shell_var_name(tok: str) -> str | None:
    m = re.match(r"^\$\{?([A-Za-z_][A-Za-z0-9_]*)", tok)
    return m.group(1) if m else None


def parse_script_invocations(
    rel: str, raw: str, all_crates: set[str]
) -> list[CargoInvocation]:
    """Extract all cargo test / cargo nextest run invocations in command position."""
    invocations: list[CargoInvocation] = []
    is_mac_tests = rel == "scripts/ci/mac-tests.sh"
    lines = logical_shell_lines(raw)
    base_os = _infer_script_base_os(rel, raw, lines)
    cur_case_os: frozenset[str] | None = None
    shell_vars: dict[str, str] = {}

    for lineno, line in lines:
        # Reset function-scoped variables at function boundaries.
        if SHELL_FUNC_START_RE.match(line):
            shell_vars = {}
            cur_case_os = None
            continue
        if line == "esac":
            cur_case_os = None
            continue

        reset_case_after_line = False
        if line.endswith(";;") or re.search(r";;\s*esac\s*$", line):
            reset_case_after_line = True

        # Track `case` arm OS tags (including single-line `case $x in a|b) cmd ;; esac`).
        m_case_inline = CASE_INLINE_RE.match(line)
        if m_case_inline:
            cur_case_os = _case_arm_os(m_case_inline.group(1))
            if "esac" in m_case_inline.group(2) or ";;" in m_case_inline.group(2):
                reset_case_after_line = True
            line = m_case_inline.group(2).strip()
            if not line:
                if reset_case_after_line:
                    cur_case_os = None
                continue
        else:
            m_case = CASE_ARM_RE.match(line)
            if m_case:
                # Always overwrite cur_case_os so non-OS arms (e.g. `*)`, `deny)`) clear it.
                cur_case_os = _case_arm_os(m_case.group(1))
                line = m_case.group(2).strip()
                if not line:
                    if reset_case_after_line:
                        cur_case_os = None
                    continue

        # Strip leading YAML `run:` prefix when scanning workflows.
        if rel.endswith((".yml", ".yaml")):
            m_run = re.match(r"^(?:-\s*)?run:\s*(.*)$", line)
            if m_run:
                line = m_run.group(1).strip()
                if not line or line == "|":
                    continue

        segs = _split_shell_segments(line)
        for seg in segs:
            if seg == "esac":
                cur_case_os = None
                continue
            # Capture simple `var=value` assignments (including before `|| return 1`).
            m_as = SHELL_ASSIGN_RE.match(seg)
            if m_as:
                val = (
                    m_as.group(2)
                    if m_as.group(2) is not None
                    else (m_as.group(3) if m_as.group(3) is not None else m_as.group(4))
                )
                shell_vars[m_as.group(1)] = val
                continue

            if not any(h in seg for h in RUNNER_LINE_HINTS):
                continue

            tokens = _tokenize_shell(seg)
            if not tokens:
                continue
            cmd_idx = _advance_to_command(tokens)
            if cmd_idx >= len(tokens):
                continue
            cmd = tokens[cmd_idx]
            rest_toks = tokens[cmd_idx + 1 :]
            eff_os = cur_case_os if cur_case_os is not None else base_os

            # Explicit callers of scripts/kessel/standalone-check.sh <crates...>
            if cmd in ("bash", "sh") and rest_toks and rest_toks[0].endswith(
                "scripts/kessel/standalone-check.sh"
            ):
                sa_pkgs = frozenset(t for t in rest_toks[1:] if t in all_crates)
                if sa_pkgs:
                    invocations.append(
                        CargoInvocation(
                            script=rel,
                            lineno=lineno,
                            packages=sa_pkgs,
                            excludes=frozenset(),
                            is_workspace=False,
                            features=frozenset(),
                            all_features=False,
                            no_default_features=False,
                            all_targets=True,
                            targets=frozenset(),
                            is_doc_only=False,
                            is_ignored_only=False,
                            has_name_filter=False,
                            has_nextest_expr=False,
                            nextest_expr="",
                            runner_os=eff_os,
                        )
                    )
                continue
            if cmd.endswith("scripts/kessel/standalone-check.sh"):
                sa_pkgs = frozenset(t for t in rest_toks if t in all_crates)
                if sa_pkgs:
                    invocations.append(
                        CargoInvocation(
                            script=rel,
                            lineno=lineno,
                            packages=sa_pkgs,
                            excludes=frozenset(),
                            is_workspace=False,
                            features=frozenset(),
                            all_features=False,
                            no_default_features=False,
                            all_targets=True,
                            targets=frozenset(),
                            is_doc_only=False,
                            is_ignored_only=False,
                            has_name_filter=False,
                            has_nextest_expr=False,
                            nextest_expr="",
                            runner_os=eff_os,
                        )
                    )
                continue

            args: list[str] | None = None
            is_nextest = False
            if cmd == "cargo":
                if rest_toks and rest_toks[0] == "test":
                    args = rest_toks[1:]
                    is_nextest = False
                elif len(rest_toks) >= 2 and rest_toks[0] == "nextest" and rest_toks[1] == "run":
                    args = rest_toks[2:]
                    is_nextest = True
            elif cmd == "clean_cargo" and len(rest_toks) >= 2:
                if rest_toks[1] == "test":
                    args = rest_toks[2:]
                    is_nextest = False
                elif len(rest_toks) >= 3 and rest_toks[1] == "nextest" and rest_toks[2] == "run":
                    args = rest_toks[3:]
                    is_nextest = True
            elif is_mac_tests and cmd == "one_run" and len(rest_toks) >= 2:
                args = rest_toks[2:]
                is_nextest = True
            elif cmd == "drill" and "--" in rest_toks:
                dd = rest_toks.index("--")
                if dd + 1 < len(rest_toks) and rest_toks[dd + 1] == "test":
                    args = rest_toks[dd + 2 :]
                    is_nextest = False

            if args is None:
                continue

            inv = _parse_cargo_test_args(
                rel, lineno, args, is_nextest, all_crates, shell_vars, eff_os
            )
            if inv is not None:
                invocations.append(inv)

        if reset_case_after_line:
            cur_case_os = None
    return invocations


def _parse_cargo_test_args(
    rel: str,
    lineno: int,
    args: list[str],
    is_nextest: bool,
    all_crates: set[str],
    shell_vars: dict[str, str],
    runner_os: frozenset[str],
) -> CargoInvocation | None:
    is_mac_tests = rel == "scripts/ci/mac-tests.sh"

    # Strip shell redirection tokens (e.g. `2>&1`, `> "$log"`, `>> file`).
    cleaned: list[str] = []
    skip_next = False
    for tok in args:
        if skip_next:
            skip_next = False
            continue
        if tok in (">", ">>", "<", "2>", "2>>", "1>", "&>"):
            skip_next = True
            continue
        if REDIR_TOK_RE.match(tok):
            continue
        cleaned.append(tok)
    args = cleaned

    pkgs: set[str] = set()
    excludes: set[str] = set()
    feats: set[str] = set()
    targets: set[str] = set()
    is_ws = False
    is_doc = False
    all_features = False
    no_default_features = False
    is_ignored_only = False
    has_name_filter = False
    nextest_expr = ""
    has_target_flag = False

    if "--" in args:
        sep = args.index("--")
        cargo_args = args[:sep]
        bin_args = args[sep + 1 :]
    else:
        cargo_args = args
        bin_args = []

    i = 0
    n = len(cargo_args)
    while i < n:
        a = cargo_args[i]
        if a in ("--no-run", "--list", "--bench", "--help", "-h"):
            return None
        if a in ("--workspace", "--all"):
            is_ws = True
            i += 1
        elif a == "--doc":
            is_doc = True
            i += 1
        elif a == "--all-features":
            all_features = True
            i += 1
        elif a == "--no-default-features":
            no_default_features = True
            i += 1
        elif a == "--lib":
            has_target_flag = True
            targets.add("lib")
            i += 1
        elif a == "--bins":
            has_target_flag = True
            targets.add("bins:*")
            i += 1
        elif a == "--tests":
            has_target_flag = True
            targets.add("tests:*")
            i += 1
        elif a == "--all-targets":
            targets.add("lib")
            targets.add("bins:*")
            targets.add("tests:*")
            i += 1
        elif a in ("-p", "--package") and i + 1 < n:
            pkgs.add(cargo_args[i + 1])
            i += 2
        elif a.startswith(("-p=", "--package=")):
            pkgs.add(a.split("=", 1)[1])
            i += 1
        elif a == "--exclude" and i + 1 < n:
            excludes.add(cargo_args[i + 1])
            i += 2
        elif a.startswith("--exclude="):
            excludes.add(a.split("=", 1)[1])
            i += 1
        elif a in ("--features", "-F") and i + 1 < n:
            for f in re.split(r"[,\s]+", cargo_args[i + 1]):
                if f:
                    feats.add(f)
            i += 2
        elif a.startswith(("--features=", "-F=")):
            for f in re.split(r"[,\s]+", a.split("=", 1)[1]):
                if f:
                    feats.add(f)
            i += 1
        elif a == "--test" and i + 1 < n:
            has_target_flag = True
            tval = cargo_args[i + 1]
            if tval.startswith("$") and is_mac_tests:
                targets.add("tests:*")
            else:
                targets.add(f"test:{tval}")
            i += 2
        elif a.startswith("--test="):
            has_target_flag = True
            tval = a.split("=", 1)[1]
            targets.add("tests:*" if (tval.startswith("$") and is_mac_tests) else f"test:{tval}")
            i += 1
        elif a == "--bin" and i + 1 < n:
            has_target_flag = True
            bval = cargo_args[i + 1]
            if bval.startswith("$") and is_mac_tests:
                targets.add("bins:*")
            else:
                targets.add(f"bin:{bval}")
            i += 2
        elif a.startswith("--bin="):
            has_target_flag = True
            bval = a.split("=", 1)[1]
            targets.add("bins:*" if (bval.startswith("$") and is_mac_tests) else f"bin:{bval}")
            i += 1
        elif a in ("-E", "--filter-expr", "--default-filter") and i + 1 < n:
            val = cargo_args[i + 1]
            nextest_expr = f"({nextest_expr}) & ({val})" if nextest_expr else val
            i += 2
        elif a.startswith(("-E=", "--filter-expr=", "--default-filter=")):
            val = a.split("=", 1)[1]
            nextest_expr = f"({nextest_expr}) & ({val})" if nextest_expr else val
            i += 1
        elif a == "--partition" and i + 1 < n:
            has_name_filter = True
            i += 2
        elif a.startswith("--partition="):
            has_name_filter = True
            i += 1
        elif a == "--run-ignored" and i + 1 < n:
            if cargo_args[i + 1] == "only":
                is_ignored_only = True
            i += 2
        elif a.startswith("--run-ignored="):
            if a.split("=", 1)[1] == "only":
                is_ignored_only = True
            i += 1
        elif a in (
            "--profile",
            "-P",
            "--test-threads",
            "-j",
            "--jobs",
            "--target",
            "--target-dir",
            "--manifest-path",
            "--color",
            "--message-format",
            "--status-level",
            "--final-status-level",
            "--retries",
            "--no-tests",
        ) and i + 1 < n:
            i += 2
        elif a.startswith("-"):
            i += 1
        elif a.startswith("$"):
            vname = _extract_shell_var_name(a)
            if vname not in NON_FILTER_SHELL_VARS:
                has_name_filter = True
            i += 1
        else:
            has_name_filter = True
            i += 1

    # Expand simple `$var` / `${var}` nextest expression assignments from the same function.
    m_vexpr = re.match(r"^\$\{?([A-Za-z_][A-Za-z0-9_]*)\}?$", nextest_expr)
    if m_vexpr and m_vexpr.group(1) in shell_vars:
        nextest_expr = shell_vars[m_vexpr.group(1)]

    # Inspect arguments after `--`.
    j = 0
    while j < len(bin_args):
        ba = bin_args[j]
        if ba in ("--list", "--bench", "--help", "-h"):
            return None
        if ba == "--ignored":
            is_ignored_only = True
            j += 1
        elif ba == "--skip":
            has_name_filter = True
            j += 2 if j + 1 < len(bin_args) else 1
        elif ba.startswith("--skip="):
            has_name_filter = True
            j += 1
        elif ba in ("--test-threads", "--color", "--format") and j + 1 < len(bin_args):
            j += 2
        elif ba.startswith("--test-threads=") or ba in LIBTEST_NON_FILTER_FLAGS:
            j += 1
        elif ba.startswith("-"):
            j += 1
        elif ba.startswith("$"):
            vname = _extract_shell_var_name(ba)
            if vname not in NON_FILTER_SHELL_VARS:
                has_name_filter = True
            j += 1
        else:
            has_name_filter = True
            j += 1

    # Recognize nextest `-E 'kind(test)'` as covering all integration tests.
    if is_nextest and nextest_expr.strip() == "kind(test)":
        has_target_flag = True
        targets.add("tests:*")
        nextest_expr = ""

    valid_pkgs = frozenset(p for p in pkgs if p in all_crates)
    if not valid_pkgs and not is_ws:
        return None

    return CargoInvocation(
        script=rel,
        lineno=lineno,
        packages=valid_pkgs,
        excludes=frozenset(excludes),
        is_workspace=is_ws,
        features=frozenset(feats),
        all_features=all_features,
        no_default_features=no_default_features,
        all_targets=not has_target_flag,
        targets=frozenset(targets),
        is_doc_only=is_doc,
        is_ignored_only=is_ignored_only,
        has_name_filter=has_name_filter,
        has_nextest_expr=bool(nextest_expr),
        nextest_expr=nextest_expr,
        runner_os=runner_os,
    )


def _invocation_applies_to_crate(inv: CargoInvocation, crate: str) -> bool:
    if inv.is_workspace:
        return crate not in inv.excludes
    return crate in inv.packages


def _invocation_enables_feature(inv: CargoInvocation, crate: str, feat: str) -> bool:
    return feat in inv.features or f"{crate}/{feat}" in inv.features


def _invocation_matches_os_selector(inv: CargoInvocation, os_selector: str) -> bool:
    """Enforce that a runner script targets the required non-Linux OS."""
    if os_selector in ("macos", "apple", "unix-non-linux"):
        return "macos" in inv.runner_os
    if os_selector == "windows":
        return "windows" in inv.runner_os
    if os_selector == "not-linux":
        return bool(inv.runner_os & {"macos", "windows"})
    if os_selector == "ios":
        return "ios" in inv.runner_os
    if os_selector == "android":
        return "android" in inv.runner_os
    return False


def _has_top_level_nextest_op(s: str, ops: tuple[str, ...]) -> bool:
    """Return True if any operator in ops or word operator `or` appears at paren
    depth 0 outside /regex/."""
    depth = 0
    in_regex = False
    escaped = False
    top_chars: list[str] = []
    for ch in s:
        if in_regex:
            if escaped:
                escaped = False
            elif ch == "\\":
                escaped = True
            elif ch == "/":
                in_regex = False
                top_chars.append(" ")
            continue
        if ch == "/":
            in_regex = True
            top_chars.append(" ")
            continue
        if ch == "(":
            depth += 1
            top_chars.append(" ")
        elif ch == ")":
            depth -= 1
            if depth < 0:
                return True
            top_chars.append(" ")
        elif depth == 0:
            if ch in ops:
                return True
            top_chars.append(ch)
    if depth != 0 or in_regex:
        return True
    return bool(re.search(r"\bor\b", "".join(top_chars)))


def _split_top_level_union(expr: str) -> list[str] | None:
    """Split a nextest expression on depth-0 `|`, rejecting unbalanced parens or
    top-level `-`, `+`, `&`, `!` operators."""
    arms: list[str] = []
    cur: list[str] = []
    depth = 0
    in_regex = False
    escaped = False
    for ch in expr:
        if in_regex:
            cur.append(ch)
            if escaped:
                escaped = False
            elif ch == "\\":
                escaped = True
            elif ch == "/":
                in_regex = False
            continue
        if ch == "/":
            in_regex = True
            cur.append(ch)
            continue
        if ch == "(":
            depth += 1
            cur.append(ch)
        elif ch == ")":
            depth -= 1
            if depth < 0:
                return None
            cur.append(ch)
        elif depth == 0 and ch in ("&", "-", "+", "!"):
            return None
        elif depth == 0 and ch == "|":
            arm = "".join(cur).strip()
            if not arm:
                return None
            arms.append(arm)
            cur = []
        else:
            cur.append(ch)
    if depth != 0 or in_regex:
        return None
    tail = "".join(cur).strip()
    if not tail:
        return None
    arms.append(tail)
    return arms


def _nextest_expr_covers_test_paths(expr: str, test_paths: set[str]) -> bool:
    """Return True iff expr is a pure `|`-union of positive `test(...)` matchers
    that matches EVERY path in test_paths."""
    if not test_paths:
        return False
    if "none(" in expr or re.search(r"\bnot\b", expr):
        return False
    arms = _split_top_level_union(expr)
    if not arms:
        return False
    matchers: list[tuple[str, object]] = []
    for arm in arms:
        m_re = re.match(r"^test\(/((?:\\.|[^/])+)/\)$", arm)
        if m_re:
            try:
                compiled = re.compile(m_re.group(1))
            except re.error:
                return False
            matchers.append(("regex", compiled))
            continue
        m_eq = re.match(r"^test\(=([^()&|!+-]+)\)$", arm)
        if m_eq:
            matchers.append(("exact", m_eq.group(1)))
            continue
        m_sub = re.match(r"^test\(([^()/=&!|+-]+)\)$", arm)
        if m_sub:
            matchers.append(("substr", m_sub.group(1)))
            continue
        return False

    for tp in test_paths:
        matched = False
        for kind, pat in matchers:
            if kind == "regex" and pat.search(tp):  # type: ignore[attr-defined]
                matched = True
                break
            if kind == "exact" and tp == pat:
                matched = True
                break
            if kind == "substr" and pat in tp:  # type: ignore[operator]
                matched = True
                break
        if not matched:
            return False
    return True


def _invocation_excludes_crate_in_expr(
    inv: CargoInvocation,
    crate: str,
    feature_test_paths: set[str] | None = None,
) -> bool:
    """Return True if a nextest -E expression filters or excludes tests for crate."""
    if not inv.has_nextest_expr:
        return False
    expr = inv.nextest_expr.strip()

    # Full-span `not (package(other) & ...)` with balanced parens and no depth-0
    # union/difference inside `not(...)` excludes only `other`, not `crate`.
    if expr.startswith("not"):
        m_open = re.match(r"^not\s*\(", expr)
        if m_open:
            open_pos = m_open.end() - 1
            close_pos = find_matching_bracket(expr, open_pos, "(", ")")
            if close_pos == len(expr) - 1 and expr[close_pos] == ")":
                inner = expr[open_pos + 1 : close_pos].strip()
                m_pkg = re.match(r"^package\(([A-Za-z0-9_-]+)\)\s*&", inner)
                if (
                    m_pkg
                    and m_pkg.group(1) != crate
                    and not _has_top_level_nextest_op(inner, ("|", "+", "-"))
                ):
                    return False

    # `k2-daemon-mac-tests.sh filter walled` excludes only named cross-platform
    # login-shell tests, leaving all target binaries and macOS-only tests active.
    if (
        inv.script == "scripts/ci/mac-tests.sh"
        and crate == "k2-daemon"
        and "k2-daemon-mac-tests.sh filter walled" in expr
    ):
        return False

    # For axis=feature, accept a positive `|`-union of `test(...)` matchers ONLY
    # when every discovered test path in the feature group matches.
    if feature_test_paths is not None and _nextest_expr_covers_test_paths(
        expr, feature_test_paths
    ):
        return False

    return True


def _resolved_invocation_features(
    inv: CargoInvocation, crate_info: CrateInfo
) -> set[str]:
    """Compute the transitively expanded feature set enabled for crate_info by inv."""
    crate = crate_info.name
    extra: set[str] = set()
    if inv.all_features:
        extra.update(crate_info.all_features.keys())
    for f in inv.features:
        if "/" in f:
            p, sf = f.split("/", 1)
            if p == crate:
                extra.add(sf)
        else:
            extra.add(f)
    return expand_crate_features(crate_info, extra, inv.no_default_features)


def _covered_targets_for_crate(
    invocations: list[CargoInvocation],
    crate_info: CrateInfo,
    req_feature: str | None,
    req_os: str | None = None,
    feature_test_paths: set[str] | None = None,
    allow_ignored_only: bool = False,
) -> set[str]:
    """Compute the union of crate targets covered by invocations."""
    crate = crate_info.name
    covered: set[str] = set()
    all_crate_targets = {tname: set(rfeats) for tname, _, rfeats in crate_info.targets}

    for inv in invocations:
        if inv.is_doc_only:
            continue
        if inv.is_ignored_only and not allow_ignored_only:
            continue
        if not _invocation_applies_to_crate(inv, crate):
            continue
        if req_os is not None and not _invocation_matches_os_selector(inv, req_os):
            continue
        if inv.has_name_filter:
            continue
        if _invocation_excludes_crate_in_expr(inv, crate, feature_test_paths):
            continue

        active_feats = _resolved_invocation_features(inv, crate_info)
        if req_feature is not None:
            if req_feature.startswith("not:"):
                dis_feat = req_feature[4:]
                if dis_feat in active_feats:
                    continue
            elif req_feature not in active_feats:
                continue
        else:
            # Full default-feature crate coverage requires all default features active.
            if crate_info.default_features and not (
                crate_info.default_features <= active_feats
            ):
                continue

        if inv.all_targets:
            for tname, rfeats in all_crate_targets.items():
                if rfeats <= active_feats:
                    covered.add(tname)
        else:
            for tok in inv.targets:
                if tok == "tests:*":
                    for tname, rfeats in all_crate_targets.items():
                        if tname.startswith("test:") and rfeats <= active_feats:
                            covered.add(tname)
                elif tok == "bins:*":
                    for tname, rfeats in all_crate_targets.items():
                        if tname.startswith("bin:") and rfeats <= active_feats:
                            covered.add(tname)
                elif tok in all_crate_targets:
                    if all_crate_targets[tok] <= active_feats:
                        covered.add(tok)
    return covered


def _crate_has_full_coverage(
    invocations: list[CargoInvocation], crate_info: CrateInfo
) -> bool:
    """Return True iff invocations cover all default-feature targets of crate."""
    default_targets = {
        tname
        for tname, _, rfeats in crate_info.targets
        if not rfeats or set(rfeats) <= crate_info.default_features
    }
    if not default_targets:
        return any(
            not inv.is_doc_only
            and not inv.is_ignored_only
            and not inv.has_name_filter
            and (
                not crate_info.default_features
                or crate_info.default_features
                <= _resolved_invocation_features(inv, crate_info)
            )
            and not _invocation_excludes_crate_in_expr(inv, crate_info.name)
            and _invocation_applies_to_crate(inv, crate_info.name)
            for inv in invocations
        )
    covered = _covered_targets_for_crate(invocations, crate_info, req_feature=None)
    return default_targets <= covered


def _crate_has_any_test_call(
    invocations: list[CargoInvocation], crate: str
) -> bool:
    return any(
        not inv.is_doc_only and _invocation_applies_to_crate(inv, crate)
        for inv in invocations
    )


def discover_all_runner_invocations(
    root: pathlib.Path, all_crates: set[str]
) -> dict[str, list[CargoInvocation]]:
    """Scan checked-in workflows and test scripts for cargo test invocations."""
    by_script: dict[str, list[CargoInvocation]] = {}
    root_resolved = root.resolve()
    for base in (".github/workflows", "scripts", "tests"):
        bp = root_resolved / base
        if not bp.is_dir():
            continue
        for dp, dns, fns in os.walk(bp):
            dns[:] = sorted(
                d for d in dns if d not in ("node_modules", "target", ".git")
            )
            dp_path = pathlib.Path(dp)
            for fname in sorted(fns):
                if not fname.endswith((".sh", ".yml", ".yaml", ".ps1", ".py")):
                    continue
                p = dp_path / fname
                rel = str(p.relative_to(root_resolved)).replace("\\", "/")
                if rel in EXCLUDED_RUNNER_PATHS:
                    continue
                if any(rel.startswith(pref) for pref in EXCLUDED_RUNNER_PREFIXES):
                    continue
                raw = p.read_text(encoding="utf-8", errors="replace")
                if not any(h in raw for h in RUNNER_LINE_HINTS):
                    continue
                if not RUNNER_FILE_HINT_RE.search(raw):
                    continue
                invs = parse_script_invocations(rel, raw, all_crates)
                if invs:
                    by_script[rel] = invs
    return by_script


# ---------------------------------------------------------------------------
# Unified boolean cfg(...) AST evaluator and fast Rust source walker
# ---------------------------------------------------------------------------


def eval_cfg_node(expr: str) -> tuple:
    e = expr.strip()
    if e.startswith("all(") and e.endswith(")"):
        return ("all", [eval_cfg_node(p) for p in _split_cfg_args(e[4:-1])])
    if e.startswith("any(") and e.endswith(")"):
        return ("any", [eval_cfg_node(p) for p in _split_cfg_args(e[4:-1])])
    if e.startswith("not(") and e.endswith(")"):
        return ("not", eval_cfg_node(e[4:-1]))
    return ("atom", e)


def _ast_holds_on(
    node: tuple,
    target_os: str,
    enabled_feats: set[str],
    unknown_value: bool = True,
) -> bool:
    """Evaluate a cfg(...) AST on (target_os, enabled_feats) with test=True."""
    k = node[0]
    if k == "all":
        return all(
            _ast_holds_on(ch, target_os, enabled_feats, unknown_value) for ch in node[1]
        )
    if k == "any":
        return any(
            _ast_holds_on(ch, target_os, enabled_feats, unknown_value) for ch in node[1]
        )
    if k == "not":
        # Negate with flipped unknown_value so unknown atoms remain conservative.
        return not _ast_holds_on(node[1], target_os, enabled_feats, not unknown_value)

    atom = node[1]
    if atom in ("test", "debug_assertions"):
        return True
    if atom == "unix":
        return target_os in ("linux", "macos", "ios", "android")
    if atom == "windows":
        return target_os == "windows"
    m_os = re.match(r'^target_os\s*=\s*"([^"]+)"$', atom)
    if m_os:
        return target_os == m_os.group(1)
    m_fam = re.match(r'^target_family\s*=\s*"([^"]+)"$', atom)
    if m_fam:
        fam = m_fam.group(1)
        if fam == "unix":
            return target_os in ("linux", "macos", "ios", "android")
        if fam == "windows":
            return target_os == "windows"
        return False
    m_ven = re.match(r'^target_vendor\s*=\s*"([^"]+)"$', atom)
    if m_ven:
        ven = m_ven.group(1)
        if ven == "apple":
            return target_os in ("macos", "ios")
        if ven == "pc":
            return target_os == "windows"
        return target_os == "linux"
    m_f = re.match(r'^feature\s*=\s*"([^"]+)"$', atom)
    if m_f:
        return m_f.group(1) in enabled_feats
    return unknown_value


def _ast_collect_features(
    node: tuple, negated: bool = False
) -> tuple[set[str], set[str]]:
    """Return (positive_features, negated_features) mentioned in cfg AST."""
    k = node[0]
    if k in ("all", "any"):
        pos: set[str] = set()
        neg: set[str] = set()
        for ch in node[1]:
            p, n = _ast_collect_features(ch, negated)
            pos |= p
            neg |= n
        return pos, neg
    if k == "not":
        return _ast_collect_features(node[1], not negated)
    m_f = re.match(r'^feature\s*=\s*"([^"]+)"$', node[1])
    if m_f:
        return (set(), {m_f.group(1)}) if negated else ({m_f.group(1)}, set())
    return set(), set()


def _classify_non_linux_os(asts: list[tuple], feats: set[str]) -> str | None:
    if all(_ast_holds_on(a, "linux", feats) for a in asts):
        return None
    runs_mac = all(_ast_holds_on(a, "macos", feats) for a in asts)
    runs_win = all(_ast_holds_on(a, "windows", feats) for a in asts)
    runs_ios = all(_ast_holds_on(a, "ios", feats) for a in asts)
    runs_and = all(_ast_holds_on(a, "android", feats) for a in asts)
    if not (runs_mac or runs_win or runs_ios or runs_and):
        return None
    if runs_mac and not runs_win and not runs_ios and not runs_and:
        return "macos"
    if runs_win and not runs_mac and not runs_ios and not runs_and:
        return "windows"
    if runs_mac and runs_ios and not runs_win and not runs_and:
        return "apple"
    if runs_ios and not runs_mac and not runs_win and not runs_and:
        return "ios"
    if runs_and and not runs_mac and not runs_win and not runs_ios:
        return "android"
    if runs_mac and runs_win:
        return "not-linux"
    if runs_mac and not runs_win:
        return "unix-non-linux"
    return "not-linux"


def _is_relevant_cfg(cfg_expr: str) -> bool:
    """Return True if a cfg(...) expression may restrict features or exclude Linux."""
    s = cfg_expr.strip()
    if s in (
        "test",
        "not(test)",
        "unix",
        "debug_assertions",
        "not(debug_assertions)",
        'target_os = "linux"',
        'target_os="linux"',
    ):
        return False
    return (
        "feature" in s
        or "target_os" in s
        or "target_vendor" in s
        or "target_family" in s
        or "windows" in s
        or "unix" in s
    )


def _is_test_attr(attr_inner: str) -> bool:
    head = attr_inner.split("(", 1)[0].strip()
    return (
        head == "test"
        or head.endswith("::test")
        or head in ("rstest", "test_case")
        or head.endswith("_test")
    )


def _extract_cfg_attr_mod(attr_inner: str) -> tuple[str | None, str | None]:
    """If attr_inner is cfg_attr(cond, path = "..."), return (cond, path)."""
    mca = re.match(r"^cfg_attr\s*\(([\s\S]*)\)$", attr_inner)
    if not mca:
        return None, None
    parts = _split_cfg_args(mca.group(1))
    if len(parts) < 2:
        return None, None
    cond = parts[0].strip()
    for p in parts[1:]:
        mp = re.match(r'^path\s*=\s*"([^"]+)"$', p.strip())
        if mp:
            return cond, mp.group(1)
    return None, None


def scan_gated_tests(
    root: pathlib.Path, crates: dict[str, CrateInfo]
) -> dict[tuple[str, str, str], GatedGroup]:
    """Fast two-pass walk over all shipped crates to discover every non-default
    feature-gated test group and non-Linux OS-only test group."""
    groups: dict[tuple[str, str, str], GatedGroup] = {}
    scrub_cache: dict[pathlib.Path, str] = {}
    root_resolved = root.resolve()

    for cname, cinfo in sorted(crates.items()):
        uni = unify_workspace_features(
            crates, {cname}, "linux", "gnu", set(), {}, False
        )
        own_def = uni.get(cname, set())

        mdir = cinfo.dir_path
        flagged_files: set[pathlib.Path] = set()
        path_edges: dict[pathlib.Path, list[str]] = {}
        file_cache: dict[pathlib.Path, str] = {}

        for _, tpath, req_feats in cinfo.targets:
            if req_feats and tpath.exists():
                flagged_files.add(tpath.resolve())

        # Pass 1: cheap regex scan to prune files without feature/OS cfgs.
        for dp, dns, fns in os.walk(mdir):
            dns[:] = sorted(
                d for d in dns if d not in ("target", "fuzz", ".git", "node_modules")
            )
            dp_path = pathlib.Path(dp)
            for fname in sorted(fns):
                if not fname.endswith(".rs"):
                    continue
                fp = dp_path / fname
                rel_parts = fp.relative_to(mdir).parts
                if rel_parts and rel_parts[0] in ("examples", "benches"):
                    continue
                if rel_parts == ("build.rs",):
                    continue
                txt = fp.read_text(encoding="utf-8", errors="replace")
                if "#[" in txt or "#![" in txt:
                    if "cfg" in txt and (
                        PASS1_CFG_RE.search(txt)
                        or (
                            any(h in txt for h in PASS1_MULTI_HINTS)
                            and PASS1_CFG_MULTI_RE.search(txt)
                        )
                    ):
                        if "mod " in txt or "test" in txt or "rstest" in txt:
                            flagged_files.add(fp)
                            file_cache[fp] = txt
                    if "path" in txt:
                        pms = PATH_ATTR_RE.findall(txt)
                        if pms:
                            path_edges[fp] = pms
                            file_cache[fp] = txt

        if not flagged_files:
            continue

        needed_files: set[pathlib.Path] = set(flagged_files)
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

        def read_cached(rp: pathlib.Path) -> str:
            txt = file_cache.get(rp)
            if txt is None:
                txt = rp.read_text(encoding="utf-8", errors="replace")
                file_cache[rp] = txt
            return txt

        def scrub_cached(rp: pathlib.Path, raw: str) -> str:
            sc = scrub_cache.get(rp)
            if sc is None:
                sc = scrub_rust(raw, keep_strings=False)
                scrub_cache[rp] = sc
            return sc

        visited: set[tuple[str, pathlib.Path, tuple[str, ...]]] = set()

        def walk_file(
            tname: str,
            path: pathlib.Path,
            mod_path: list[str],
            is_root: bool,
            is_mod_rs: bool,
            inherited_cfgs: tuple[str, ...],
        ) -> None:
            if not path.exists():
                return
            rp = (
                path
                if path.is_absolute() and ".." not in path.parts
                else path.resolve()
            )
            sub_dir_cand = (
                rp.parent if (is_root or is_mod_rs) else (rp.parent / rp.stem)
            )
            if (
                not inherited_cfgs
                and rp not in needed_files
                and sub_dir_cand not in needed_dirs
            ):
                return
            key = (tname, rp, inherited_cfgs)
            if key in visited:
                return
            visited.add(key)

            raw = read_cached(rp)
            if "test" not in raw and "mod " not in raw and "rstest" not in raw:
                return
            scrubbed = scrub_cached(rp, raw)
            rel_file = str(rp.relative_to(root_resolved)).replace("\\", "/")

            def record_test(fn_name: str, cur_mod_path: list[str], all_cfgs: list[str]) -> None:
                if not all_cfgs:
                    return
                asts = [eval_cfg_node(c) for c in all_cfgs]
                if all(_ast_holds_on(a, "linux", own_def) for a in asts):
                    return
                test_path = "::".join(cur_mod_path + [fn_name])

                pos_feats: set[str] = set()
                neg_feats: set[str] = set()
                for a in asts:
                    pf, nf = _ast_collect_features(a)
                    pos_feats |= pf
                    neg_feats |= nf

                nondef_pos = sorted(f for f in pos_feats if f not in own_def)
                neg_defaults = sorted(f for f in neg_feats if f in own_def)
                neg_set = set(neg_defaults)
                base_unlocked = (own_def - neg_set) | pos_feats

                # Dimension 2: non-default Cargo feature gate.
                # Handles single features, `any(feature="a", feature="b")`,
                # `all(feature="a", not(feature="def"))`, `all(not(def1), not(def2))`,
                # `all(target_os="macos", not(feature="def"))`, and `any(feature, macos)`.
                feat_selectors: list[str] = []
                all_oses = ("linux", "macos", "windows", "ios", "android")
                for f in nondef_pos:
                    for test_os in all_oses:
                        # Either enabling `f` alone (with negated defaults off) unlocks the test
                        # (handles `any(f1, f2)` and `all(f, not(def))`), OR removing `f` from
                        # `base_unlocked` breaks an otherwise-passing cfg (handles `all(f1, f2)`).
                        base_no_pos = all(
                            _ast_holds_on(a, test_os, own_def - neg_set)
                            for a in asts
                        )
                        only_f = (not base_no_pos) and all(
                            _ast_holds_on(a, test_os, (own_def - neg_set) | {f})
                            for a in asts
                        )
                        without_f = all(
                            _ast_holds_on(a, test_os, base_unlocked - {f})
                            for a in asts
                        )
                        with_all = all(
                            _ast_holds_on(a, test_os, base_unlocked) for a in asts
                        )
                        if only_f or (with_all and not without_f):
                            feat_selectors.append(f)
                            break
                for df in neg_defaults:
                    for test_os in all_oses:
                        with_df_off = all(
                            _ast_holds_on(a, test_os, base_unlocked) for a in asts
                        )
                        with_df_on = all(
                            _ast_holds_on(a, test_os, base_unlocked | {df})
                            for a in asts
                        )
                        if with_df_off and not with_df_on:
                            feat_selectors.append(f"not:{df}")
                            break

                for sel in feat_selectors:
                    gkey = ("feature", cname, sel)
                    g = groups.get(gkey)
                    if g is None:
                        g = GatedGroup(
                            axis="feature",
                            crate=cname,
                            selector=sel,
                            sample_file=rel_file,
                        )
                        groups[gkey] = g
                    g.test_count += 1
                    g.targets.add(tname)
                    g.test_paths.add(test_path)

                # Dimension 3: non-Linux OS-only gate (evaluated with base_unlocked
                # so e.g. `all(macos, not(feature="def"))` and `all(windows, feature="opt")`
                # are tracked on BOTH feature and OS!).
                os_tag = _classify_non_linux_os(asts, base_unlocked)
                if os_tag is not None:
                    gkey = ("os", cname, os_tag)
                    g = groups.get(gkey)
                    if g is None:
                        g = GatedGroup(
                            axis="os",
                            crate=cname,
                            selector=os_tag,
                            sample_file=rel_file,
                        )
                        groups[gkey] = g
                    g.test_count += 1
                    g.targets.add(tname)
                    g.test_paths.add(test_path)

            def walk_region(
                start: int,
                end: int,
                cur_mod_path: list[str],
                cur_dir: pathlib.Path,
                cur_is_mod_dir: bool,
                region_cfgs: list[str],
            ) -> None:
                local_cfgs = list(region_cfgs)
                pending_attrs: list[str] = []
                i = start
                while i < end:
                    m = TOK_RE.search(scrubbed, i, end)
                    if not m:
                        break
                    tok = m.group(0)
                    pos = m.start()
                    if tok in ("#[", "#!["):
                        lb = pos + len(tok) - 1
                        rb = find_matching_bracket(scrubbed, lb, "[", "]")
                        raw_attr = raw[lb + 1 : rb]
                        if "//" in raw_attr or "/*" in raw_attr:
                            inner = scrub_rust(raw_attr, keep_strings=True).strip()
                        else:
                            inner = raw_attr.strip()
                        if tok == "#![":
                            mc = re.match(r"^cfg\s*\(([\s\S]*)\)$", inner)
                            if mc and _is_relevant_cfg(mc.group(1)):
                                local_cfgs.append(mc.group(1).strip())
                            else:
                                mca = re.match(r"^cfg_attr\s*\(([\s\S]*)\)$", inner)
                                if mca:
                                    parts = _split_cfg_args(mca.group(1))
                                    if len(parts) >= 2:
                                        cond = parts[0].strip()
                                        for p in parts[1:]:
                                            mc_in = re.match(
                                                r"^cfg\s*\(([\s\S]*)\)$", p.strip()
                                            )
                                            if mc_in:
                                                comb = f"any(not({cond}), {mc_in.group(1).strip()})"
                                                if _is_relevant_cfg(comb):
                                                    local_cfgs.append(comb)
                        else:
                            pending_attrs.append(inner)
                        i = rb + 1
                    elif tok == "mod":
                        m_id = re.match(
                            r"\s+([A-Za-z_][A-Za-z0-9_]*)\s*([\{;])",
                            scrubbed[m.end() : end],
                        )
                        if not m_id:
                            pending_attrs.clear()
                            i = m.end()
                            continue
                        mname, sep = m_id.group(1), m_id.group(2)
                        mod_cfgs: list[str] = []
                        custom_path: str | None = None
                        cfg_attr_paths: list[tuple[str, str]] = []
                        for a in pending_attrs:
                            mc = re.match(r"^cfg\s*\(([\s\S]*)\)$", a)
                            if mc and _is_relevant_cfg(mc.group(1)):
                                mod_cfgs.append(mc.group(1).strip())
                            mp = re.match(r'^path\s*=\s*"([^"]+)"$', a)
                            if mp:
                                custom_path = mp.group(1)
                            ca_cond, ca_path = _extract_cfg_attr_mod(a)
                            if ca_cond and ca_path:
                                cfg_attr_paths.append((ca_cond, ca_path))
                        pending_attrs.clear()
                        next_cfgs = local_cfgs + mod_cfgs
                        if sep == "{":
                            open_brace = m.end() + m_id.end() - 1
                            rb = find_matching_bracket(scrubbed, open_brace, "{", "}")
                            if custom_path is not None:
                                sub_dir = cur_dir / custom_path
                            elif cur_is_mod_dir:
                                sub_dir = cur_dir / mname
                            else:
                                sub_dir = cur_dir / rp.stem / mname
                            walk_region(
                                open_brace + 1,
                                rb,
                                cur_mod_path + [mname],
                                sub_dir,
                                True,
                                next_cfgs,
                            )
                            i = rb + 1
                        else:
                            # External module file (including cfg_attr(..., path = "..."))
                            base_dir = (
                                cur_dir if cur_is_mod_dir else (cur_dir / rp.stem)
                            )
                            if cfg_attr_paths:
                                for ca_cond, ca_path in cfg_attr_paths:
                                    extra = (
                                        [ca_cond] if _is_relevant_cfg(ca_cond) else []
                                    )
                                    for cand in (
                                        cur_dir / ca_path,
                                        base_dir / ca_path,
                                    ):
                                        if cand.is_file():
                                            walk_file(
                                                tname,
                                                cand,
                                                cur_mod_path + [mname],
                                                False,
                                                cand.name == "mod.rs",
                                                tuple(next_cfgs + extra),
                                            )
                                            break
                            elif custom_path is not None:
                                for cand in (
                                    cur_dir / custom_path,
                                    base_dir / custom_path,
                                ):
                                    if cand.is_file():
                                        walk_file(
                                            tname,
                                            cand,
                                            cur_mod_path + [mname],
                                            False,
                                            cand.name == "mod.rs",
                                            tuple(next_cfgs),
                                        )
                                        break
                            else:
                                cand1 = base_dir / f"{mname}.rs"
                                cand2 = base_dir / mname / "mod.rs"
                                if cand1.is_file():
                                    walk_file(
                                        tname,
                                        cand1,
                                        cur_mod_path + [mname],
                                        False,
                                        False,
                                        tuple(next_cfgs),
                                    )
                                elif cand2.is_file():
                                    walk_file(
                                        tname,
                                        cand2,
                                        cur_mod_path + [mname],
                                        False,
                                        True,
                                        tuple(next_cfgs),
                                    )
                            i = m.end() + m_id.end()
                    elif tok == "fn":
                        m_id = re.match(
                            r"\s+([A-Za-z_][A-Za-z0-9_]*)\b", scrubbed[m.end() : end]
                        )
                        is_test = False
                        fn_cfgs: list[str] = []
                        for a in pending_attrs:
                            if _is_test_attr(a):
                                is_test = True
                            mc = re.match(r"^cfg\s*\(([\s\S]*)\)$", a)
                            if mc and _is_relevant_cfg(mc.group(1)):
                                fn_cfgs.append(mc.group(1).strip())
                            mca = re.match(r"^cfg_attr\s*\(([\s\S]*)\)$", a)
                            if mca:
                                parts = _split_cfg_args(mca.group(1))
                                if len(parts) >= 2 and any(
                                    _is_test_attr(p.strip()) for p in parts[1:]
                                ):
                                    is_test = True
                                    if _is_relevant_cfg(parts[0]):
                                        fn_cfgs.append(parts[0].strip())
                        pending_attrs.clear()
                        if is_test and m_id:
                            record_test(m_id.group(1), cur_mod_path, local_cfgs + fn_cfgs)
                        j = m.end()
                        while j < end:
                            ch = scrubbed[j]
                            if ch == ";":
                                j += 1
                                break
                            if ch == "{":
                                j = find_matching_bracket(scrubbed, j, "{", "}") + 1
                                break
                            if ch == "(":
                                j = find_matching_bracket(scrubbed, j, "(", ")") + 1
                            elif ch == "[":
                                j = find_matching_bracket(scrubbed, j, "[", "]") + 1
                            else:
                                j += 1
                        i = j
                    elif tok == "{":
                        pending_attrs.clear()
                        i = find_matching_bracket(scrubbed, pos, "{", "}") + 1
                    else:
                        pending_attrs.clear()
                        i = m.end()

            walk_region(
                0,
                len(scrubbed),
                mod_path,
                rp.parent,
                is_root or is_mod_rs,
                list(inherited_cfgs),
            )

        for tname, tpath, req_feats in cinfo.targets:
            init_cfgs = tuple(f'feature = "{f}"' for f in req_feats)
            walk_file(tname, tpath, [], True, False, init_cfgs)

    return groups


# ---------------------------------------------------------------------------
# Dimension 4: tests/cli/*.sh discovery & helper reachability
# ---------------------------------------------------------------------------


def _parse_cli_parity_needs_tool(root: pathlib.Path) -> set[str]:
    parity = root / "scripts/cli-parity.sh"
    if not parity.is_file():
        return set()
    raw = parity.read_text(encoding="utf-8", errors="replace")
    m = re.search(r"NEEDS_A_TOOL=\(\n(.*?)\n\)", raw, re.S)
    if not m:
        return set()
    out: set[str] = set()
    for line in m.group(1).splitlines():
        s = strip_shell_comment(line).strip()
        if not s:
            continue
        qm = re.match(r'^"([A-Za-z0-9_.-]+\.sh)\|', s)
        if qm:
            out.add(qm.group(1))
    return out


def _extract_cmd_substitutions(line: str) -> list[str]:
    """Extract inner command text from top-level `$(...)` substitutions."""
    out: list[str] = []
    i = 0
    n = len(line)
    in_sq = False
    while i < n:
        ch = line[i]
        if ch == "'" and not in_sq:
            in_sq = True
            i += 1
            continue
        if ch == "'" and in_sq:
            in_sq = False
            i += 1
            continue
        if not in_sq and ch == "$" and i + 1 < n and line[i + 1] == "(":
            end = find_matching_bracket(line, i + 1, "(", ")")
            out.append(line[i + 2 : end])
            i = end + 1
            continue
        i += 1
    return out


def _seg_invokes_cli_test(seg: str, cli_name: str) -> bool:
    if cli_name not in seg:
        return False
    tokens = _tokenize_shell(seg)
    if not tokens:
        return False
    cmd_idx = _advance_to_command(tokens)
    if cmd_idx >= len(tokens):
        return False
    cmd = tokens[cmd_idx]
    rest = tokens[cmd_idx + 1 :]
    if cmd in ("echo", "printf", "fail", "pass", "bad", "ok"):
        return False
    if cmd == cli_name or cmd.endswith(f"/{cli_name}"):
        return True
    if cmd in ("bash", "sh", "zsh"):
        for tok in rest:
            if tok.startswith("-"):
                continue
            if tok == cli_name or tok.endswith(f"/{cli_name}"):
                return True
            break
    if cmd in ("run_parallel_cmds", "run_web_parallel_cmds"):
        for arg in rest:
            if cli_name not in arg:
                continue
            for inner_seg in _split_shell_segments(arg):
                if _seg_invokes_cli_test(inner_seg, cli_name):
                    return True
    return False


def _script_invokes_cli_test(script_path: pathlib.Path, cli_name: str) -> bool:
    """Return True iff script_path executes cli_name in command position (not in
    comments, heredocs, echo/printf, or plain string variable assignments)."""
    if not script_path.is_file():
        return False
    raw = script_path.read_text(encoding="utf-8", errors="replace")
    if cli_name not in raw:
        return False
    for _, line in logical_shell_lines(raw):
        if cli_name not in line:
            continue
        candidates = list(_split_shell_segments(line))
        for sub in _extract_cmd_substitutions(line):
            if cli_name in sub:
                candidates.extend(_split_shell_segments(sub))
        for seg in candidates:
            if _seg_invokes_cli_test(seg, cli_name):
                return True
    return False


def _extract_sourced_cli_helpers(raw: str, helper_names: set[str]) -> set[str]:
    """Return the subset of helper_names actually sourced via `source`/`.`."""
    sourced: set[str] = set()
    if not any(h in raw for h in helper_names):
        return sourced
    for _, line in logical_shell_lines(raw):
        if not any(h in line for h in helper_names):
            continue
        for seg in _split_shell_segments(line):
            tokens = _tokenize_shell(seg)
            if not tokens:
                continue
            cmd_idx = _advance_to_command(tokens)
            if cmd_idx + 1 >= len(tokens):
                continue
            if tokens[cmd_idx] not in ("source", "."):
                continue
            target = tokens[cmd_idx + 1]
            for h in helper_names:
                if target == h or target.endswith(f"/{h}"):
                    sourced.add(h)
    return sourced


def scan_cli_suites(
    root: pathlib.Path,
) -> tuple[set[str], set[str], set[str], set[str]]:
    """Return (ci_scripts, parity_scripts, need_manifest, helpers)."""
    cli_dir = root / "tests/cli"
    if not cli_dir.is_dir():
        return set(), set(), set(), set()

    all_cli = sorted(p.name for p in cli_dir.glob("*.sh") if p.is_file())
    helpers = {s for s in all_cli if s.startswith("_")}
    non_helpers = [s for s in all_cli if not s.startswith("_")]

    checks_sh = root / "scripts/ci/checks.sh"
    ci_scripts: set[str] = set()
    if checks_sh.is_file():
        checks_raw = checks_sh.read_text(encoding="utf-8", errors="replace")
        checks_lines = logical_shell_lines(checks_raw)
        non_helper_set = set(non_helpers)
        for _, line in checks_lines:
            if "tests/cli/" not in line:
                continue
            candidates = list(_split_shell_segments(line))
            for sub in _extract_cmd_substitutions(line):
                if "tests/cli/" in sub:
                    candidates.extend(_split_shell_segments(sub))
            for s in re.findall(r"tests/cli/([A-Za-z0-9_.-]+\.sh)", line):
                if s in non_helper_set and s not in ci_scripts:
                    if any(_seg_invokes_cli_test(seg, s) for seg in candidates):
                        ci_scripts.add(s)

    has_cli_parity = (root / "scripts/cli-parity.sh").is_file()
    needs_tool = _parse_cli_parity_needs_tool(root)

    parity_scripts: set[str] = set()
    need_manifest: set[str] = set()
    for s in non_helpers:
        if s in ci_scripts:
            continue
        txt = (cli_dir / s).read_text(encoding="utf-8", errors="replace")
        is_bash_only = bool(re.search(r"^# bash-only\b", txt, re.M))
        if has_cli_parity and not is_bash_only and s not in needs_tool:
            parity_scripts.add(s)
        else:
            need_manifest.add(s)

    return ci_scripts, parity_scripts, need_manifest, helpers


def verify_cli_helpers_active(
    root: pathlib.Path,
    helpers: set[str],
    active_cli_scripts: set[str],
    inactive_cli_scripts: set[str],
) -> list[str]:
    """Verify every tests/cli/_*.sh helper is transitively sourced from at least
    one active non-helper script (rejecting dead helper cycles, unstarted-legacy,
    manual-box, tests/packaging, and tests/garden)."""
    if not helpers:
        return []

    root_resolved = root.resolve()
    cli_dir = root_resolved / "tests/cli"

    # Build helper -> helpers reverse/forward edges and active-root -> helper edges.
    helper_to_helpers: dict[str, set[str]] = {h: set() for h in helpers}
    active_sourced: set[str] = set()

    for base in ("tests", "scripts"):
        bp = root_resolved / base
        if not bp.is_dir():
            continue
        for dp, dns, fns in os.walk(bp):
            dns[:] = sorted(
                d for d in dns if d not in ("node_modules", "target", ".git")
            )
            dp_path = pathlib.Path(dp)
            for fname in sorted(fns):
                if not fname.endswith(".sh"):
                    continue
                fp = dp_path / fname
                rel = str(fp.relative_to(root_resolved)).replace("\\", "/")
                if any(rel.startswith(pref) for pref in EXCLUDED_RUNNER_PREFIXES):
                    continue
                if fp.parent == cli_dir:
                    if fname in helpers:
                        raw = fp.read_text(encoding="utf-8", errors="replace")
                        helper_to_helpers[fname] = (
                            _extract_sourced_cli_helpers(raw, helpers) - {fname}
                        )
                        continue
                    if fname in inactive_cli_scripts:
                        continue
                    if fname not in active_cli_scripts:
                        continue
                raw = fp.read_text(encoding="utf-8", errors="replace")
                active_sourced |= _extract_sourced_cli_helpers(raw, helpers)
                if active_sourced == helpers:
                    return []

    # BFS from active_sourced across helper_to_helpers.
    reachable: set[str] = set(active_sourced)
    queue = list(active_sourced)
    while queue:
        cur = queue.pop()
        for nxt in helper_to_helpers.get(cur, ()):
            if nxt not in reachable:
                reachable.add(nxt)
                queue.append(nxt)

    errs: list[str] = []
    for h in sorted(helpers):
        if h not in reachable:
            errs.append(
                f"unsourced helper tests/cli/{h}: not transitively sourced by any active script"
            )
    return errs


# ---------------------------------------------------------------------------
# TSV parsers & shared field validation
# ---------------------------------------------------------------------------


def _parse_tsv(
    path: pathlib.Path, expected_header: tuple[str, ...]
) -> tuple[list[tuple[int, list[str]]], list[str]]:
    if not path.is_file():
        return [], [f"manifest not found: {path}"]
    errs: list[str] = []
    rows: list[tuple[int, list[str]]] = []
    seen_header = False
    for lineno, raw in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        if not raw.strip() or raw.lstrip().startswith("#"):
            continue
        cols = raw.split("\t")
        if len(cols) != len(expected_header):
            errs.append(
                f"{path.name}:{lineno}: expected {len(expected_header)} tab-separated columns, got {len(cols)}"
            )
            continue
        if not seen_header:
            if tuple(cols) != expected_header:
                errs.append(
                    f"{path.name}:{lineno}: bad header {tuple(cols)!r}, expected {expected_header!r}"
                )
            seen_header = True
            continue
        rows.append((lineno, cols))
    if not seen_header:
        errs.append(f"{path.name}: missing header row")
    return rows, errs


def _validate_dated_fields(
    label: str,
    status: str,
    owner: str,
    last_verified: str,
    why: str,
    dated_statuses: set[str],
    today: datetime.date,
    errs: list[str],
    warns: list[str],
) -> None:
    if not why.strip():
        errs.append(f"{label}: empty why column")
    if status in dated_statuses:
        if not OWNER_RE.match(owner):
            errs.append(
                f"{label}: status={status} requires a neutral owner name (got {owner!r})"
            )
        if not DATE_RE.match(last_verified):
            errs.append(
                f"{label}: status={status} requires YYYY-MM-DD last_verified (got {last_verified!r})"
            )
        else:
            try:
                d = datetime.date.fromisoformat(last_verified)
            except ValueError:
                errs.append(
                    f"{label}: status={status} has invalid calendar date {last_verified!r}"
                )
            else:
                if d > today + datetime.timedelta(days=1):
                    errs.append(
                        f"{label}: last_verified {last_verified!r} is in the future (today={today.isoformat()})"
                    )
                else:
                    age = (today - d).days
                    if age > STALE_DAYS:
                        warns.append(
                            f"WARN: stale (>{STALE_DAYS}d): {label} "
                            f"(status={status}, owner={owner}, last_verified={last_verified}, age={age}d)"
                        )
    else:
        if owner != "-":
            errs.append(
                f"{label}: status={status} must use '-' for owner (got {owner!r})"
            )
        if last_verified != "-":
            errs.append(
                f"{label}: status={status} must use '-' for last_verified (got {last_verified!r})"
            )


def _normalize_repo_rel_path(root: pathlib.Path, raw_path: str) -> str | None:
    """Normalize raw_path relative to root; return None if absolute or escaping root."""
    if not raw_path or os.path.isabs(raw_path):
        return None
    root_res = root.resolve()
    try:
        resolved = (root_res / raw_path).resolve()
        rel = resolved.relative_to(root_res)
    except ValueError:
        return None
    return str(rel).replace("\\", "/")


def _resolve_runner_list(
    runner_field: str, ctx: str, errs: list[str]
) -> list[str]:
    if runner_field == "-":
        return []
    parts = [r.strip() for r in runner_field.split(",")]
    if any(not p for p in parts):
        errs.append(f"{ctx}: empty comma segment in runner list {runner_field!r}")
        return [p for p in parts if p]
    return parts


# ---------------------------------------------------------------------------
# Main offline gate check
# ---------------------------------------------------------------------------


def check_offline(args: argparse.Namespace) -> int:
    root = pathlib.Path(args.root).resolve()
    try:
        today = (
            datetime.date.fromisoformat(args.today)
            if args.today
            else datetime.datetime.now(datetime.timezone.utc).date()
        )
    except ValueError:
        print(f"ERROR: invalid --today date: {args.today!r}", file=sys.stderr)
        return 2

    errs: list[str] = []
    warns: list[str] = []

    crates, load_errs = load_shipped_crates(root)
    errs.extend(load_errs)
    all_crate_names = set(crates.keys())

    runner_invs = discover_all_runner_invocations(root, all_crate_names)
    all_active_invs = [inv for lst in runner_invs.values() for inv in lst]
    gated_groups = scan_gated_tests(root, crates)
    ci_cli, parity_cli, cli_need_manifest, cli_helpers = scan_cli_suites(root)

    if args.print_discovered:
        print(
            json.dumps(
                {
                    "shipped_crates": len(crates),
                    "gated_groups": {
                        f"{k[0]}:{k[1]}:{k[2]}": {
                            "count": v.test_count,
                            "targets": sorted(v.targets),
                            "sample": v.sample_file,
                        }
                        for k, v in sorted(gated_groups.items())
                    },
                    "cli_ci": len(ci_cli),
                    "cli_parity": len(parity_cli),
                    "cli_need_manifest": sorted(cli_need_manifest),
                    "cli_helpers": sorted(cli_helpers),
                },
                indent=2,
            )
        )
        return 0

    # ── Dimension 1: Shipped crates manifest ────────────────────────────────
    crates_tsv = root / "scripts/ci/test-coverage-crates.tsv"
    raw_crate_rows, tsv_errs = _parse_tsv(crates_tsv, CRATES_HEADER)
    errs.extend(tsv_errs)

    crate_rows: dict[str, CrateRow] = {}
    prev_crate = ""
    for lineno, cols in raw_crate_rows:
        row = CrateRow(lineno, cols[0], cols[1], cols[2], cols[3], cols[4], cols[5])
        if prev_crate and row.crate < prev_crate:
            errs.append(
                f"{crates_tsv.name}:{lineno}: unsorted row {row.crate!r} after {prev_crate!r}"
            )
        prev_crate = row.crate
        if row.crate in crate_rows:
            errs.append(f"{crates_tsv.name}:{lineno}: duplicate crate {row.crate!r}")
            continue
        crate_rows[row.crate] = row

        label = f"crates/{row.crate}"
        if row.status not in CRATE_VALID_STATUSES:
            errs.append(f"{crates_tsv.name}:{lineno}: invalid status {row.status!r}")
            continue
        _validate_dated_fields(
            label,
            row.status,
            row.owner,
            row.last_verified,
            row.why,
            CRATE_DATED_STATUSES,
            today,
            errs,
            warns,
        )

        if row.crate not in crates:
            errs.append(
                f"{crates_tsv.name}:{lineno}: stale crate row {row.crate!r} (not a shipped crate)"
            )
            continue
        cinfo = crates[row.crate]
        runners = _resolve_runner_list(row.runner, f"{crates_tsv.name}:{lineno}", errs)
        ci_invs = runner_invs.get("scripts/ci/checks.sh", [])

        if row.status == "ci":
            if runners != ["scripts/ci/checks.sh"]:
                errs.append(
                    f"{crates_tsv.name}:{lineno}: status=ci must use runner 'scripts/ci/checks.sh' (got {row.runner!r})"
                )
            elif not _crate_has_full_coverage(ci_invs, cinfo):
                errs.append(
                    f"{crates_tsv.name}:{lineno}: {row.crate} is marked status=ci, "
                    "but scripts/ci/checks.sh does not run all default-feature targets of this crate"
                )
        elif row.status == "ci+script":
            if "scripts/ci/checks.sh" not in runners or len(runners) < 2:
                errs.append(
                    f"{crates_tsv.name}:{lineno}: status=ci+script must list scripts/ci/checks.sh plus at least one full runner script"
                )
            else:
                if not _crate_has_any_test_call(ci_invs, row.crate):
                    errs.append(
                        f"{crates_tsv.name}:{lineno}: {row.crate} is marked ci+script, "
                        "but scripts/ci/checks.sh has no test call for it"
                    )
                script_invs: list[CargoInvocation] = []
                for r in runners:
                    if not (root / r).is_file():
                        errs.append(
                            f"{crates_tsv.name}:{lineno}: runner script does not exist: {r}"
                        )
                    elif r != "scripts/ci/checks.sh":
                        script_invs.extend(runner_invs.get(r, []))
                if not _crate_has_full_coverage(script_invs, cinfo):
                    errs.append(
                        f"{crates_tsv.name}:{lineno}: {row.crate} is marked ci+script, "
                        f"but its runner scripts ({row.runner}) do not cover all default-feature targets"
                    )
        elif row.status == "script":
            if not runners:
                errs.append(
                    f"{crates_tsv.name}:{lineno}: status=script requires runner script path(s)"
                )
            else:
                script_invs = []
                for r in runners:
                    if not (root / r).is_file():
                        errs.append(
                            f"{crates_tsv.name}:{lineno}: runner script does not exist: {r}"
                        )
                    else:
                        script_invs.extend(runner_invs.get(r, []))
                if not _crate_has_full_coverage(script_invs, cinfo):
                    errs.append(
                        f"{crates_tsv.name}:{lineno}: {row.crate} is marked status=script, "
                        f"but {row.runner} does not run all default-feature targets of this crate"
                    )
        elif row.status == "untested-legacy":
            if row.runner != "-":
                errs.append(
                    f"{crates_tsv.name}:{lineno}: status=untested-legacy must use '-' for runner"
                )
            if _crate_has_any_test_call(all_active_invs, row.crate):
                errs.append(
                    f"{crates_tsv.name}:{lineno}: stale untested-legacy row for {row.crate} "
                    "(a checked-in script invokes tests for it; promote status and tighten ceiling)"
                )
        elif row.status == "partial-legacy":
            if not runners:
                errs.append(
                    f"{crates_tsv.name}:{lineno}: status=partial-legacy requires runner script path(s)"
                )
            else:
                part_invs: list[CargoInvocation] = []
                for r in runners:
                    if not (root / r).is_file():
                        errs.append(
                            f"{crates_tsv.name}:{lineno}: runner script does not exist: {r}"
                        )
                    else:
                        part_invs.extend(runner_invs.get(r, []))
                if not _crate_has_any_test_call(part_invs, row.crate):
                    errs.append(
                        f"{crates_tsv.name}:{lineno}: {row.crate} is marked partial-legacy, "
                        f"but {row.runner} has no cargo test invocation for it"
                    )
            if _crate_has_full_coverage(ci_invs, cinfo):
                errs.append(
                    f"{crates_tsv.name}:{lineno}: stale partial-legacy row for {row.crate} "
                    "(scripts/ci/checks.sh runs the full crate; promote to status=ci)"
                )
        elif row.status == "desktop-only":
            for r in runners:
                if not (root / r).is_file():
                    errs.append(
                        f"{crates_tsv.name}:{lineno}: runner script does not exist: {r}"
                    )
            if _crate_has_full_coverage(ci_invs, cinfo):
                errs.append(
                    f"{crates_tsv.name}:{lineno}: stale desktop-only row for {row.crate} "
                    "(scripts/ci/checks.sh runs the full crate; promote to status=ci)"
                )

    for cname in sorted(all_crate_names):
        if cname not in crate_rows:
            errs.append(
                f"unlisted shipped crate: {cname} (add to scripts/ci/test-coverage-crates.tsv or wire into scripts/ci/checks.sh)"
            )

    crate_counts: dict[str, int] = {}
    for row in crate_rows.values():
        crate_counts[row.status] = crate_counts.get(row.status, 0) + 1

    if crate_counts.get("untested-legacy", 0) > args.untested_crates_ceiling:
        errs.append(
            f"untested-legacy crate count is {crate_counts.get('untested-legacy', 0)}, "
            f"above ceiling {args.untested_crates_ceiling}"
        )
    if crate_counts.get("partial-legacy", 0) > args.partial_crates_ceiling:
        errs.append(
            f"partial-legacy crate count is {crate_counts.get('partial-legacy', 0)}, "
            f"above ceiling {args.partial_crates_ceiling}"
        )
    if crate_counts.get("desktop-only", 0) > args.desktop_only_ceiling:
        errs.append(
            f"desktop-only crate count is {crate_counts.get('desktop-only', 0)}, "
            f"above ceiling {args.desktop_only_ceiling}"
        )

    # ── Dimensions 2 & 3: Feature-gated and OS-only test groups ─────────────
    gated_tsv = root / "scripts/ci/test-coverage-gated.tsv"
    raw_gated_rows, tsv_errs = _parse_tsv(gated_tsv, GATED_HEADER)
    errs.extend(tsv_errs)

    gated_rows: dict[tuple[str, str, str], GatedRow] = {}
    prev_gkey: tuple[str, str, str] | None = None
    for lineno, cols in raw_gated_rows:
        row = GatedRow(
            lineno,
            cols[0],
            cols[1],
            cols[2],
            cols[3],
            cols[4],
            cols[5],
            cols[6],
            cols[7],
        )
        if prev_gkey is not None and row.key < prev_gkey:
            errs.append(
                f"{gated_tsv.name}:{lineno}: unsorted row {row.key!r} after {prev_gkey!r}"
            )
        prev_gkey = row.key
        if row.key in gated_rows:
            errs.append(f"{gated_tsv.name}:{lineno}: duplicate row {row.key!r}")
            continue
        gated_rows[row.key] = row

        label = f"{row.axis}:{row.crate}:{row.selector}"
        if row.axis not in GATED_VALID_AXES:
            errs.append(f"{gated_tsv.name}:{lineno}: invalid axis {row.axis!r}")
            continue
        if row.axis == "os" and row.selector not in VALID_OS_SELECTORS:
            errs.append(
                f"{gated_tsv.name}:{lineno}: invalid os selector {row.selector!r}"
            )
            continue
        if row.status not in GATED_VALID_STATUSES:
            errs.append(f"{gated_tsv.name}:{lineno}: invalid status {row.status!r}")
            continue
        _validate_dated_fields(
            label,
            row.status,
            row.owner,
            row.last_verified,
            row.why,
            GATED_DATED_STATUSES,
            today,
            errs,
            warns,
        )

        if row.key not in gated_groups:
            errs.append(
                f"{gated_tsv.name}:{lineno}: stale gated-test row {label} "
                "(no matching gated tests found in source)"
            )
            continue

        grp = gated_groups[row.key]
        cinfo = crates[row.crate]
        runners = _resolve_runner_list(row.runner, f"{gated_tsv.name}:{lineno}", errs)

        if row.status == "ci":
            if row.axis != "feature":
                errs.append(
                    f"{gated_tsv.name}:{lineno}: status=ci is only valid for axis=feature"
                )
            elif runners != ["scripts/ci/checks.sh"]:
                errs.append(
                    f"{gated_tsv.name}:{lineno}: status=ci must use runner 'scripts/ci/checks.sh' (got {row.runner!r})"
                )
            else:
                ci_invs = runner_invs.get("scripts/ci/checks.sh", [])
                covered = _covered_targets_for_crate(
                    ci_invs,
                    cinfo,
                    req_feature=row.selector,
                    feature_test_paths=grp.test_paths,
                )
                missing_t = sorted(grp.targets - covered)
                if missing_t:
                    errs.append(
                        f"{gated_tsv.name}:{lineno}: {label} is marked status=ci, "
                        f"but scripts/ci/checks.sh does not cover target(s) {missing_t} with --features {row.selector}"
                    )
        elif row.status == "script":
            if not runners:
                errs.append(
                    f"{gated_tsv.name}:{lineno}: status=script requires runner script path(s)"
                )
            else:
                script_invs = []
                for r in runners:
                    if not (root / r).is_file():
                        errs.append(
                            f"{gated_tsv.name}:{lineno}: runner script does not exist: {r}"
                        )
                    else:
                        script_invs.extend(runner_invs.get(r, []))
                req_feat = row.selector if row.axis == "feature" else None
                req_os = row.selector if row.axis == "os" else None
                covered = _covered_targets_for_crate(
                    script_invs,
                    cinfo,
                    req_feature=req_feat,
                    req_os=req_os,
                    feature_test_paths=(
                        grp.test_paths if row.axis == "feature" else None
                    ),
                )
                missing_t = sorted(grp.targets - covered)
                if missing_t:
                    os_hint = f" on {req_os}" if req_os else ""
                    errs.append(
                        f"{gated_tsv.name}:{lineno}: {label} is marked status=script, "
                        f"but {row.runner} does not cover target(s) {missing_t}{os_hint}"
                    )
        else:
            if row.runner != "-":
                errs.append(
                    f"{gated_tsv.name}:{lineno}: status={row.status} must use '-' for runner"
                )
            if row.status == "unrun-legacy":
                req_feat = row.selector if row.axis == "feature" else None
                req_os = row.selector if row.axis == "os" else None
                covered = _covered_targets_for_crate(
                    all_active_invs,
                    cinfo,
                    req_feature=req_feat,
                    req_os=req_os,
                    feature_test_paths=(
                        grp.test_paths if row.axis == "feature" else None
                    ),
                )
                if grp.targets <= covered:
                    errs.append(
                        f"{gated_tsv.name}:{lineno}: stale unrun-legacy row {label} "
                        "(covered by checked-in runner(s); promote status and tighten ceiling)"
                    )

    for gkey in sorted(gated_groups):
        if gkey not in gated_rows:
            g = gated_groups[gkey]
            errs.append(
                f"unlisted gated test group: {g.axis} {g.crate} {g.selector} "
                f"({g.test_count} test(s), targets={sorted(g.targets)}, e.g. {g.sample_file})"
            )

    feat_unrun = sum(
        1
        for r in gated_rows.values()
        if r.axis == "feature" and r.status == "unrun-legacy"
    )
    feat_manual = sum(
        1
        for r in gated_rows.values()
        if r.axis == "feature" and r.status in ("manual-hw", "manual-tool")
    )
    os_unrun = sum(
        1 for r in gated_rows.values() if r.axis == "os" and r.status == "unrun-legacy"
    )
    os_manual = sum(
        1
        for r in gated_rows.values()
        if r.axis == "os" and r.status in ("manual-hw", "manual-tool")
    )

    if feat_unrun > args.unrun_feature_ceiling:
        errs.append(
            f"unrun-legacy feature group count is {feat_unrun}, above ceiling {args.unrun_feature_ceiling}"
        )
    if feat_manual > args.manual_feature_ceiling:
        errs.append(
            f"manual feature group count is {feat_manual}, above ceiling {args.manual_feature_ceiling}"
        )
    if os_unrun > args.unrun_os_ceiling:
        errs.append(
            f"unrun-legacy os group count is {os_unrun}, above ceiling {args.unrun_os_ceiling}"
        )
    if os_manual > args.manual_os_ceiling:
        errs.append(
            f"manual os group count is {os_manual}, above ceiling {args.manual_os_ceiling}"
        )

    # ── Dimension 4: tests/cli/*.sh manifest ────────────────────────────────
    cli_tsv = root / "scripts/ci/test-coverage-cli.tsv"
    raw_cli_rows, tsv_errs = _parse_tsv(cli_tsv, CLI_HEADER)
    errs.extend(tsv_errs)

    cli_rows: dict[str, CliRow] = {}
    prev_cli = ""
    for lineno, cols in raw_cli_rows:
        row = CliRow(lineno, cols[0], cols[1], cols[2], cols[3], cols[4], cols[5])
        if prev_cli and row.script < prev_cli:
            errs.append(
                f"{cli_tsv.name}:{lineno}: unsorted row {row.script!r} after {prev_cli!r}"
            )
        prev_cli = row.script
        if row.script in cli_rows:
            errs.append(f"{cli_tsv.name}:{lineno}: duplicate script {row.script!r}")
            continue
        cli_rows[row.script] = row

        label = f"tests/cli/{row.script}"
        if row.status not in CLI_VALID_STATUSES:
            errs.append(f"{cli_tsv.name}:{lineno}: invalid status {row.status!r}")
            continue
        _validate_dated_fields(
            label,
            row.status,
            row.owner,
            row.last_verified,
            row.why,
            CLI_DATED_STATUSES,
            today,
            errs,
            warns,
        )

        if row.script in ci_cli:
            errs.append(
                f"{cli_tsv.name}:{lineno}: stale row {row.script} "
                "(already run by scripts/ci/checks.sh; remove row and tighten ceiling)"
            )
            continue
        if row.script in parity_cli:
            errs.append(
                f"{cli_tsv.name}:{lineno}: stale row {row.script} "
                "(covered by scripts/cli-parity.sh; remove row and tighten ceiling)"
            )
            continue
        if row.script not in cli_need_manifest:
            errs.append(
                f"{cli_tsv.name}:{lineno}: stale row {row.script} (file does not exist in tests/cli/)"
            )
            continue

    inactive_cli = {
        r.script
        for r in cli_rows.values()
        if r.status in ("unstarted-legacy", "manual-box")
    }
    active_cli = set(ci_cli) | set(parity_cli)

    # Validate CLI `status=script` rows with canonicalized paths, then compute
    # active reachability via fixed-point (rejecting dead 2-cycles).
    script_cli_runners: dict[str, list[str]] = {}
    script_cli_errored: set[str] = set()
    for row in cli_rows.values():
        if row.script not in cli_need_manifest:
            continue
        if row.status == "script":
            runners = _resolve_runner_list(
                row.runner, f"{cli_tsv.name}:{row.lineno}", errs
            )
            if not runners:
                errs.append(
                    f"{cli_tsv.name}:{row.lineno}: status=script requires runner script path(s)"
                )
                script_cli_errored.add(row.script)
            else:
                norm_list: list[str] = []
                for r in runners:
                    nr = _normalize_repo_rel_path(root, r)
                    if nr is None:
                        errs.append(
                            f"{cli_tsv.name}:{row.lineno}: runner path escapes repository root: {r!r}"
                        )
                        script_cli_errored.add(row.script)
                        continue
                    rp = root / nr
                    if nr == f"tests/cli/{row.script}":
                        errs.append(
                            f"{cli_tsv.name}:{row.lineno}: {row.script} cannot list itself as runner"
                        )
                        script_cli_errored.add(row.script)
                    elif nr == "scripts/cli-parity.sh":
                        errs.append(
                            f"{cli_tsv.name}:{row.lineno}: scripts/cli-parity.sh skips {row.script}; name an active runner"
                        )
                        script_cli_errored.add(row.script)
                    elif any(nr.startswith(pref) for pref in EXCLUDED_RUNNER_PREFIXES):
                        errs.append(
                            f"{cli_tsv.name}:{row.lineno}: {nr} is a packaging/garden self-test, not an active CLI suite runner"
                        )
                        script_cli_errored.add(row.script)
                    elif nr.startswith("tests/cli/") and nr[len("tests/cli/") :] in inactive_cli:
                        other_name = nr[len("tests/cli/") :]
                        errs.append(
                            f"{cli_tsv.name}:{row.lineno}: runner {nr} is itself inactive ({cli_rows[other_name].status})"
                        )
                        script_cli_errored.add(row.script)
                    elif not rp.is_file():
                        errs.append(
                            f"{cli_tsv.name}:{row.lineno}: runner script does not exist: {r}"
                        )
                        script_cli_errored.add(row.script)
                    elif not _script_invokes_cli_test(rp, row.script):
                        errs.append(
                            f"{cli_tsv.name}:{row.lineno}: runner {r} does not invoke {row.script}"
                        )
                        script_cli_errored.add(row.script)
                    else:
                        norm_list.append(nr)
                if norm_list and row.script not in script_cli_errored:
                    script_cli_runners[row.script] = norm_list
        else:
            if row.runner != "-":
                errs.append(
                    f"{cli_tsv.name}:{row.lineno}: status={row.status} must use '-' for runner"
                )

    # Fixed-point reachability: a `status=script` CLI test is active iff at least
    # one of its valid runners is either an active non-tests/cli script or an
    # already-active tests/cli script.
    changed_cli = True
    while changed_cli:
        changed_cli = False
        for s, nrunners in script_cli_runners.items():
            if s in active_cli:
                continue
            for nr in nrunners:
                if not nr.startswith("tests/cli/"):
                    active_cli.add(s)
                    changed_cli = True
                    break
                parent_cli = nr[len("tests/cli/") :]
                if parent_cli in active_cli:
                    active_cli.add(s)
                    changed_cli = True
                    break

    for s in sorted(script_cli_runners):
        if s not in active_cli:
            row = cli_rows[s]
            errs.append(
                f"{cli_tsv.name}:{row.lineno}: runner cycle or inactive chain for {s}: not reachable from any active runner"
            )
            inactive_cli.add(s)

    for s in sorted(cli_need_manifest):
        if s not in cli_rows:
            errs.append(
                f"unstarted tests/cli/{s}: wire into scripts/ci/checks.sh or register in scripts/ci/test-coverage-cli.tsv"
            )

    # Verify every tests/cli/_*.sh helper is transitively sourced from an active script.
    errs.extend(verify_cli_helpers_active(root, cli_helpers, active_cli, inactive_cli))

    cli_unstarted = sum(1 for r in cli_rows.values() if r.status == "unstarted-legacy")
    cli_manual = sum(1 for r in cli_rows.values() if r.status == "manual-box")
    if cli_unstarted > args.unstarted_cli_ceiling:
        errs.append(
            f"unstarted-legacy tests/cli count is {cli_unstarted}, above ceiling {args.unstarted_cli_ceiling}"
        )
    if cli_manual > args.manual_cli_ceiling:
        errs.append(
            f"manual-box tests/cli count is {cli_manual}, above ceiling {args.manual_cli_ceiling}"
        )

    for w in warns:
        print(w, file=sys.stderr)
    if errs:
        print(f"test-coverage-gate: FAIL ({len(errs)} error(s)):", file=sys.stderr)
        for e in errs:
            print(f"  ERROR: {e}", file=sys.stderr)
        return 1

    feat_total = sum(1 for g in gated_groups.values() if g.axis == "feature")
    os_total = sum(1 for g in gated_groups.values() if g.axis == "os")
    print(
        f"test-coverage-gate: OK ("
        f"crates={len(crates)} [untested {crate_counts.get('untested-legacy', 0)}/{args.untested_crates_ceiling}, "
        f"partial {crate_counts.get('partial-legacy', 0)}/{args.partial_crates_ceiling}, "
        f"desktop {crate_counts.get('desktop-only', 0)}/{args.desktop_only_ceiling}]; "
        f"features={feat_total} [unrun {feat_unrun}/{args.unrun_feature_ceiling}, manual {feat_manual}/{args.manual_feature_ceiling}]; "
        f"os={os_total} [unrun {os_unrun}/{args.unrun_os_ceiling}, manual {os_manual}/{args.manual_os_ceiling}]; "
        f"cli={len(ci_cli) + len(parity_cli) + len(cli_need_manifest)} "
        f"[ci={len(ci_cli)}, parity={len(parity_cli)}, helpers={len(cli_helpers)}, "
        f"unstarted {cli_unstarted}/{args.unstarted_cli_ceiling}, manual {cli_manual}/{args.manual_cli_ceiling}]; "
        f"{len(warns)} stale warning(s))"
    )
    return 0


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(description="Four-axis offline test-coverage gate.")
    sub = p.add_subparsers(dest="cmd", required=True)
    co = sub.add_parser("check-offline", help="Run all four offline coverage checks.")
    co.add_argument(
        "--root",
        default=str(pathlib.Path(__file__).resolve().parents[2]),
        help="Repository root directory.",
    )
    co.add_argument("--today", default=None, help="Override UTC date (YYYY-MM-DD).")
    co.add_argument(
        "--print-discovered",
        action="store_true",
        help="Print discovered groups as JSON and exit 0.",
    )
    co.add_argument(
        "--untested-crates-ceiling", type=int, default=UNTESTED_CRATES_CEILING
    )
    co.add_argument(
        "--partial-crates-ceiling", type=int, default=PARTIAL_CRATES_CEILING
    )
    co.add_argument(
        "--desktop-only-ceiling", type=int, default=DESKTOP_ONLY_CEILING
    )
    co.add_argument(
        "--unrun-feature-ceiling", type=int, default=UNRUN_FEATURE_GROUPS_CEILING
    )
    co.add_argument(
        "--manual-feature-ceiling", type=int, default=MANUAL_FEATURE_CEILING
    )
    co.add_argument(
        "--unrun-os-ceiling", type=int, default=UNRUN_OS_GROUPS_CEILING
    )
    co.add_argument("--manual-os-ceiling", type=int, default=MANUAL_OS_CEILING)
    co.add_argument(
        "--unstarted-cli-ceiling", type=int, default=UNSTARTED_CLI_CEILING
    )
    co.add_argument("--manual-cli-ceiling", type=int, default=MANUAL_CLI_CEILING)
    co.set_defaults(func=check_offline)
    return p


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    return args.func(args)


if __name__ == "__main__":
    raise SystemExit(main())
