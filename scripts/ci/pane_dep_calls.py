"""pane-dep-guard.sh calls: every `cargo build` of k2-daemon or k2-node in
the tracked tree, classified, so a shipped daemon build can't dodge the
guard (S2b-2).

Usage: python3 -I scripts/ci/pane_dep_calls.py <repo root> <pane crate>...

The files: every tracked shell script (*.sh, *.bash, or no extension with a
shell #! line), GitHub workflow and PKGBUILD (git ls-files). Each command is
read the way the shell splits it (quotes removed, backslash continuations
joined, `&&`, `||`, `;`, `|` and parentheses splitting commands, `$(...)`,
backticks, `sh -c`/`bash -c` strings and `eval` read inside; a brace group's
`{` is no command). A guarded build has one form, on one
logical line:

    bash scripts/ci/pane-dep-guard.sh release <args> && cargo build <args> || exit 1

the guard run by bash (never echoed or printed), not itself behind `||` or
`|`, joined to the build by `&&` alone, and the build followed by
`|| exit N` or `|| return N`, so a failed guard stops the script in every
context (set -e does not stop a failed `&&` list, and is off inside a
function called from `if`, `&&` or `||`). The one other form is
PKGBUILD's brace group: the chain on its own line between `{` and
`} || <var>=$?`. A guard on the line before, `guard || true`, or `;`, `||`
or `|` between guard and build is no guard. A command runs `cargo build`
when it holds `cargo` (by any path, or a $CARGO variable) then `build` (or
its alias `b`), and is not a message (echo, printf, grep, ...); words
between `cargo` and `build` (+toolchain, --locked, --config...) on a
release build of the daemon are refused (the guard reads only the words
after `build`). Its packages
and binaries are read in every spelling: -p X, -pX, --package X,
--package=X, --bin X, --bin=X, quoted or not, and an array variable
(`"${NAME[@]}"`) is read from its NAME=( ... ) in the tree. One that
touches k2-daemon or k2-node is then:

  - a debug or test build (no --release): not shipped; counted, allowed;
  - the workspace form (--workspace with every pane crate excluded): the
    command right before it must be `pane-dep-guard.sh release --expect
    workspace` with the same arguments;
  - a named form (-p): when it builds k2-daemon, the command right before
    it must be `pane-dep-guard.sh release --expect daemon` with the same
    arguments (build-local.sh's macOS daemon: no pinned set), or, for an
    array, some tracked file must run `pane-dep-guard.sh release` over
    that array (release.sh), every other word of the call among that
    guard's own, and the array never changed by `NAME+=(...)` or
    `NAME[i]=`; a -p k2-node build alone is allowed;
  - anything else FAILS: a bare --bin (it selects every workspace member),
    the workspace form keeping a pane crate, or a command it can't read
    (a variable it can't resolve, unbalanced quotes) that runs cargo build
    and may build them.

RUSTC_BOOTSTRAP: allowed only in the guard's own resolution
query (BOOTSTRAP_ALLOWED: read-only, its own throwaway target folder, never
a build whose output ships). It FAILS on any `cargo build` command (in its
words or its inline environment), and anywhere in a script that runs a
release build: an export, an assignment of its own, or a workflow env key.
"""

import pathlib
import re
import shlex
import subprocess
import sys

DAEMONISH = ("k2-daemon", "k2-node")
# Commands that only print or match text: a `cargo build` in their words is
# a message, never a run.
MESSAGE = {"echo", "printf", "fail", "die", "say", "pass", "pass_or", "grep", "egrep", "sed", "awk", "cat", "ok",
           "check", "[", "[[", "test", "read", "local", "declare", "warn", "note", "log", "info", "msg"}
# Known variables: (file, name) -> why it can't add a daemon package.
REVIEWED_VARS = {
    ("scripts/lib/build-binaries.sh", "args"): "k2_build_mac_k5_cli's --target slices for the k5-cli build",
    ("scripts/ci/pane-dep-guard.sh", "lock"): "the guard's own --locked, on a --unit-graph query",
    ("scripts/ci/mac-tests.sh", "helper"): "the helper programs k2-daemon's tests start (DAEMON_HELPERS), debug builds for the tests",
    ("scripts/ptyd-survival/compat.sh", "crate"): "an old release's k2-ptyd checked out on its own (--bin k2-ptyd), a debug build",
    ("scripts/kessel/pty-install-rehearsal.sh", "work"): "a throwaway crate outside the workspace that depends on the kessel-pty package alone, a debug build",
    # The xy brand build (scripts/brand/xy-build.sh): debug builds
    # only (no --release), one program per call.
    ("scripts/brand/xy-build.sh", "b"): "scripts/brand/shipped-bins-linux.txt's programs (:106) and the fixed bite list k5-cli k2-root-helper k2-daemon (:164): no pane crate, debug builds",
    # The k5 brand build (scripts/brand/k5-build.sh:111): the same list, the
    # same shape.
    ("scripts/brand/k5-build.sh", "b"): "scripts/brand/shipped-bins-linux.txt's programs, one quoted -p/--bin per call: no pane crate, debug builds (no --release), never shipped",
    # The Intel cross-build's optional target: --target slices only.
    ("scripts/lib/build-binaries.sh", "K2_MAC_TARGET_ARGS"): "k2_build_mac_binaries' optional --target \"$K2_MAC_TARGET\" (:119), on the sidecar array's call: a target, never a package",
    ("scripts/macos-daemon-helper-app.sh", "targs"): "the standalone rebuild's optional --target \"$K2_MAC_TARGET\" (:736), on the sidecar array's call: a target, never a package",
    # The Podman 5 app test (tests/linux/run_apps_podman5_lima.sh:113): its
    # build() wrapper passes its callers' arguments on.
    ("tests/linux/run_apps_podman5_lima.sh", "@"): "build()'s callers in this file: a debug -p k2-daemon, and release -p k2-root-helper and -p k2-app-engine, inside a throwaway test VM; no release daemon, nothing shipped",
}
# Known release builds that name no package, each by its exact command:
# (file, command) -> why it never builds the daemon and the pane together.
REVIEWED_NO_PACKAGE = {
    ("cli/k2", "k2 compute run --distro ubuntu@24.04 --mem 16G --needs profile:tauri-linux,rust@stable,node@22 -- cargo build --release"):
        "k2 compute run's help text (a heredoc, never run): its Tauri example builds another project's workspace",
}
# Known files whose `cargo build` is a stand-in that never runs cargo.
EXEMPT_FILES = {
    "tests/packaging/fixtures/release-dry-fixture.sh": "the release dry run's stand-in build-binaries.sh (its cargo is a stub on PATH)",
    "scripts/measure-clean-build.sh": "a build-time measurement on a scratch checkout; what it builds is thrown away, never shipped",
    "tests/packaging/pane-dep-guard-calls.sh": "this check's own test: its spellings are data it writes into copies of the tree",
    "tests/packaging/release-profile-gate.sh": "the Fat-LTO gate's own test: its cargo builds are fixture text it writes into scratch trees for that gate, never run",
}
# Known folders: vendored upstream trees that build their own crates by
# their own manifests, never a K2 crate.
EXEMPT_PREFIXES = {"vendor/": "vendored upstream code (its tools build their own manifests)"}


def exempt(rel):
    return rel in EXEMPT_FILES or any(rel.startswith(p) for p in EXEMPT_PREFIXES)
# The one allowed use of RUSTC_BOOTSTRAP: the guard's --unit-graph query.
BOOTSTRAP_ALLOWED = ("scripts/ci/pane-dep-guard.sh",
                     'graph="$(CARGO_TARGET_DIR="$tdir/target" CARGO_CACHE_RUSTC_INFO=0 RUSTC_BOOTSTRAP=1 '
                     'cargo build ${lock[@]+"${lock[@]}"} "$@" -Z unstable-options --unit-graph 2>"$err")" || rc=$?')
VAR = re.compile(r"^\$\{?([A-Za-z_][A-Za-z0-9_]*)(\[@\]|\[\*\])?\}?$")
# Options whose value can't name a package: a variable there is fine.
VALUE_OPTS = {"--target", "--profile", "-j", "--jobs", "--target-dir", "--message-format", "--color", "--config"}


def guard_of(words):
    """(expect, args) when the command `words` is the guard run by bash
    (`bash <path>scripts/ci/pane-dep-guard.sh release ...`), else None: a
    message that names it (echo, printf ...) is no guard."""
    if len(words) < 3 or words[0] != "bash" \
            or not (words[1] == "scripts/ci/pane-dep-guard.sh" or words[1].endswith("/scripts/ci/pane-dep-guard.sh")) \
            or words[2] != "release":
        return None
    rest = words[3:]
    exp = None
    if rest[:1] == ["--expect"] and len(rest) > 1:
        exp, rest = rest[1], rest[2:]
    return exp, rest


# A word that runs cargo: `cargo` by any path, or a $CARGO-like variable.
CARGO_WORD = re.compile(r"^(?:\S*/)?cargo$|^\$\{?[A-Za-z_]*CARGO[A-Za-z_]*\}?$")
# cargo's own options before the subcommand that take a value.
CARGO_GLOBAL_VALUE = {"--config", "-Z", "--color", "-C", "--target-dir", "--manifest-path"}


def cargo_build_at(seg, i):
    """(words between cargo and build, index after build) when seg[i] runs
    `cargo [options] build` (or `b`), else None."""
    if not CARGO_WORD.match(seg[i]):
        return None
    j, pre = i + 1, []
    while j < len(seg) and (seg[j].startswith("-") or seg[j].startswith("+")):
        pre.append(seg[j])
        if seg[j] in CARGO_GLOBAL_VALUE and j + 1 < len(seg):
            pre.append(seg[j + 1])
            j += 1
        j += 1
    if j < len(seg) and seg[j] in ("build", "b"):
        return pre, j + 1
    return None


# Words that open a command without being one: `if`, `then`, `!` ...
KEYWORDS = {"if", "then", "elif", "else", "while", "until", "do", "!", "time"}
SHELLS = ("sh", "bash", "zsh", "dash", "ksh")


def bare(seg, guard=False):
    """seg without a brace group's `{` and the shell keywords before its
    command (`if eval ...`, `then cargo build ...`). guard: a `!` stays (a
    negated guard is no guard)."""
    k = 0
    while k < len(seg) and (seg[k] == "{" or seg[k] in KEYWORDS) and not (guard and seg[k] == "!"):
        k += 1
    return seg[k:]


def shell_c(seg):
    """The command string of `sh -c '...'` (any path to the shell, and -c in
    a cluster such as -ec or -xc), else None."""
    if not seg or seg[0].rsplit("/", 1)[-1] not in SHELLS:
        return None
    for k in range(1, len(seg) - 1):
        if re.match(r"^-[A-Za-z]*c[A-Za-z]*$", seg[k]):
            return seg[k + 1]
        if not seg[k].startswith("-"):
            return None
    return None


def shellish(root, rel):
    p = root / rel
    if rel.endswith((".sh", ".bash")) or p.name == "PKGBUILD":
        return True
    if rel.startswith(".github/workflows/") and rel.endswith((".yml", ".yaml")):
        return True
    if "." not in p.name and p.is_file():
        try:
            first = p.open("rb").readline(200)
        except OSError:
            return False
        return first.startswith(b"#!") and re.search(rb"\b(ba|z|da)?sh\b", first) is not None
    return False


def strip_comment(line):
    """line without its shell comment: an unquoted `#` that starts a word
    and the rest of the line (a backslash inside a comment continues
    nothing)."""
    quote, k = None, 0
    while k < len(line):
        c = line[k]
        if quote == "'":
            if c == "'":
                quote = None
        elif c == "\\":
            k += 1
        elif quote == '"':
            if c == '"':
                quote = None
        elif c in "'\"":
            quote = c
        elif c == "#" and (k == 0 or line[k - 1] in " \t;&|()"):
            return line[:k].rstrip()
        k += 1
    return line


def continued(t):
    """t ends in an unescaped backslash: the line goes on."""
    return (len(t) - len(t.rstrip("\\"))) % 2 == 1


def logical_lines(text):
    out, cur, start = [], "", 0
    for i, line in enumerate(text.split("\n"), 1):
        t = line.strip()
        if not cur and (not t or t.startswith("#")):
            continue
        if not cur:
            start = i
        t = strip_comment(t)
        cur += " " + (t[:-1] if continued(t) else t)
        if continued(t):
            continue
        out.append((start, " ".join(cur.split())))
        cur = ""
    if cur:
        out.append((start, " ".join(cur.split())))
    return out


def tokens(s):
    s = re.sub(r"\$\{\{[^}]*\}\}", "$GITHUB_EXPR", s)
    lex = shlex.shlex(s, posix=True, punctuation_chars=";&|()<>")
    lex.whitespace_split = True
    lex.commenters = "#"
    return list(lex)


def segments(toks):
    """(separators before it, words) of each command: every `&&`, `||`,
    `;`, `|`, `(` or `)` token since the command before, joined ('' at the
    start), so `x || ( guard` is `||(`, never just `(`."""
    seg, sep = [], ""
    for t in toks:
        if t and all(c in ";&|()" for c in t) and t not in ("&",):
            if seg:
                yield sep, seg
                seg, sep = [], ""
            sep += t
        else:
            seg.append(t)
    if seg:
        yield sep, seg


def backticks(cmd):
    """The commands inside `...` in a command line (read before the line is
    split into words: a backtick command may hold spaces)."""
    parts = cmd.split("`")
    return [parts[k] for k in range(1, len(parts) - 1, 2)]


def inner_substitutions(tok):
    """The commands inside $( ... ) in one word."""
    out, i = [], 0
    while True:
        i = tok.find("$(", i)
        if i < 0:
            return out
        depth, j = 1, i + 2
        while j < len(tok) and depth:
            depth += {"(": 1, ")": -1}.get(tok[j], 0)
            j += 1
        out.append(tok[i + 2:j - 1])
        i = j


def arrays(root, files):
    """({name: [(file, words)]} of every NAME=( ... ), {names any file
    changes with NAME+=( ... ) or NAME[i]=...}: a change in another file
    than the definition (sourced into it) counts too)."""
    defs, changed = {}, set()
    for rel in files:
        if exempt(rel) or rel.startswith("tests/"):
            continue
        text = (root / rel).read_text(errors="replace")
        here = set()
        for m in re.finditer(r"^\s*(?:local\s+)?([A-Za-z_][A-Za-z0-9_]*)=\(([^)]*)\)", text, re.M):
            body = "\n".join(l.split("#", 1)[0] for l in m.group(2).split("\n"))
            try:
                defs.setdefault(m.group(1), []).append((rel, tokens(body)))
                here.add(m.group(1))
            except ValueError:
                continue
        for m in re.finditer(r"(?:^|[\s;&|(])([A-Za-z_][A-Za-z0-9_]*)(?:\+=\(|\[[^]]*\]\+?=)", text, re.M):
            changed.add(m.group(1))
    return defs, changed


# cargo build's short options that take a value: in a cluster (-rp x), the
# letters after one are its value.
SHORT_VALUE = set("pjFZCe")


def is_release(words):
    """A release build: --release, its short -r (alone or in a cluster such
    as -rq or -rpk2-daemon), or any --profile."""
    for w in words:
        if w == "--release" or w.startswith("--profile"):
            return True
        if re.match(r"^-[A-Za-z]", w) and not w.startswith("--"):
            for c in w[1:]:
                if c == "r":
                    return True
                if c in SHORT_VALUE or not c.isalpha():
                    break
    return False


def opts(args, flag, short=None):
    out, i = [], 0
    while i < len(args):
        a = args[i]
        if a == flag or (short and a == short):
            if i + 1 < len(args):
                out.append(args[i + 1])
            i += 2
            continue
        if a.startswith(flag + "="):
            out.append(a[len(flag) + 1:])
        elif short and a.startswith(short) and len(a) > len(short) and not a.startswith("--"):
            out.append(a[len(short):])
        i += 1
    return out


def main(argv):
    root, pane = pathlib.Path(argv[1]), argv[2:]
    files = subprocess.run(["git", "-C", str(root), "ls-files"], check=True, capture_output=True, text=True).stdout.split("\n")
    files = [f for f in files if f and shellish(root, f)]
    defs, changed = arrays(root, files)
    # Each array a guard runs over: the words of each such guard.
    guarded_arrays = {}
    for rel in files:
        if exempt(rel) or rel.startswith("tests/"):
            continue
        for _n, c in logical_lines((root / rel).read_text(errors="replace")):
            if "pane-dep-guard.sh" not in c:
                continue
            try:
                segs = list(segments(tokens(c)))
            except ValueError:
                continue
            for _sep, seg in segs:
                g = guard_of(bare(seg, guard=True))
                if not g:
                    continue
                for w in g[1]:
                    m = VAR.match(w)
                    if m and m.group(2) == "[@]":
                        guarded_arrays.setdefault(m.group(1), []).append(g[1])
    bad, counts = [], {"debug": 0, "workspace": 0, "named": 0, "node": 0, "array": 0}
    release_files = set()

    def classify(rel, n, raw, args, guard, stops, pre):
        """guard: the guard joined to it by `&&` ((expect, args)) or None;
        stops: it is followed by `|| exit/return N` or sits in PKGBUILD's
        listed brace group; pre: words between cargo and build."""
        where = "%s:%d" % (rel, n)
        before = "the guard joined by && (`bash scripts/ci/pane-dep-guard.sh release <args> && cargo build <args> || exit 1`)"
        nostop = ("%s: `%s` is guarded but not followed by `|| exit 1` (or `|| return 1`): a failed guard must stop the "
                  "script in every context (set -e does not stop a failed `&&` list); write "
                  "`guard ... && cargo build ... || exit 1`" % (where, raw))
        if "--unit-graph" in args:
            return
        # Redirections are no arguments: `> log`, `>> log`, `2> log`, `<x`.
        clean, k = [], 0
        while k < len(args):
            a = args[k]
            if a and all(c in "<>&" for c in a) and ("<" in a or ">" in a):
                if clean and clean[-1].isdigit():
                    clean.pop()
                k += 2
                continue
            clean.append(a)
            k += 1
        args = clean
        expanded, unknown, from_arrays, site = [], [], [], []
        for k, a in enumerate(args):
            if k and args[k - 1] in VALUE_OPTS:
                expanded.append(a)
                site.append(a)
                continue
            m = VAR.match(a)
            if m:
                name = m.group(1)
                if (rel, name) in REVIEWED_VARS:
                    continue
                if name in defs and m.group(2):
                    if len({tuple(t) for _r, t in defs[name]}) != 1:
                        unknown.append(a + " (defined more than one way)")
                        continue
                    if name in changed:
                        unknown.append(a + " (changed by NAME+=(...) or NAME[i]=)")
                        continue
                    expanded += defs[name][0][1]
                    from_arrays.append(name)
                else:
                    unknown.append(a)
                continue
            if "$" in a:
                names = re.findall(r"\$\{?([A-Za-z_][A-Za-z0-9_]*|[@*])", a)
                if not names or not all((rel, x) in REVIEWED_VARS for x in names):
                    unknown.append(a)
                continue
            expanded.append(a)
            site.append(a)
        pkgs = opts(expanded, "--package", "-p")
        bins = opts(expanded, "--bin")
        excludes = opts(expanded, "--exclude")
        named_daemonish = [x for x in pkgs + bins if x in DAEMONISH]
        loose = [a for a in expanded if any(d in a for d in DAEMONISH)]
        # A release build with no -p selects the workspace's default members
        # (or, with --workspace/--all, every member): the daemon and the pane
        # with it. --manifest-path of a member (crates/<name>/Cargo.toml)
        # builds that member; another manifest is another project.
        if not pkgs and is_release(expanded) and not unknown and (rel, raw) not in REVIEWED_NO_PACKAGE:
            manifests = opts(expanded, "--manifest-path")
            members = [re.search(r"(?:^|/)crates/([^/]+)/Cargo\.toml$", m) for m in manifests]
            if not manifests or all(m in ("Cargo.toml", "./Cargo.toml") for m in manifests):
                named_daemonish = named_daemonish or ["k2-daemon"]
            elif any(m and m.group(1) in DAEMONISH for m in members):
                named_daemonish = named_daemonish or [next(m.group(1) for m in members if m and m.group(1) in DAEMONISH)]
        if len(from_arrays) > 1:
            bad.append("%s: `%s` expands %s: one array per call, so the guard over it reads every word"
                       % (where, raw, " and ".join('"${%s[@]}"' % a for a in from_arrays)))
            return
        if unknown:
            bad.append("%s: unknown: `%s` runs cargo build with %s, which this check can't read; spell the packages out, use an array defined in the tree, or review the variable in REVIEWED_VARS" % (where, raw, ", ".join(unknown)))
            return
        if not named_daemonish and not loose:
            return
        if not is_release(expanded):
            counts["debug"] += 1
            return
        if pre:
            bad.append("%s: `%s` puts %s between cargo and build: the guard reads only the words after build; put them there"
                       % (where, raw, " ".join(pre)))
            return
        ws = "--workspace" in expanded or "--all" in expanded
        if ws:
            missing = [x for x in pane if x not in excludes]
            if missing or pkgs:
                bad.append("%s: `%s`: the workspace form excludes every pane crate (missing: %s) and names no -p" % (where, raw, ", ".join(missing) or "none"))
                return
            g = guard
            if not g or g[1] != args or g[0] != "workspace":
                bad.append("%s: `%s` does not come right after `pane-dep-guard.sh release --expect workspace` with the same arguments, as %s" % (where, raw, before))
                return
            if not stops:
                bad.append(nostop)
                return
            counts["workspace"] += 1
            return
        if not pkgs:
            bad.append("%s: `%s` names no package: a --bin selects every workspace member, the pane's crates too; name the packages (-p), or use --workspace --exclude %s" % (where, raw, " --exclude ".join(pane)))
            return
        if any(x in pane for x in pkgs):
            bad.append("%s: `%s` builds a pane crate with the daemon's" % (where, raw))
            return
        if "k2-daemon" not in pkgs:
            counts["node"] += 1
            return
        from_array = from_arrays[0] if from_arrays else None
        if from_array:
            if from_array not in guarded_arrays:
                bad.append("%s: `%s`: no tracked file runs `pane-dep-guard.sh release` over \"${%s[@]}\"" % (where, raw, from_array))
                return
            extra = [a for a in site if not any(a in g for g in guarded_arrays[from_array])]
            if extra:
                bad.append("%s: `%s` adds %s to \"${%s[@]}\", which no `pane-dep-guard.sh release` over that array checks"
                           % (where, raw, " ".join(extra), from_array))
                return
            counts["array"] += 1
            return
        g = guard
        if not g or g[1] != args:
            bad.append("%s: `%s` does not come right after `pane-dep-guard.sh release` with the same arguments, as %s" % (where, raw, before))
            return
        if rel != "scripts/build-local.sh" and g[0] != "daemon":
            bad.append("%s: `%s`: a -p k2-daemon release build is guarded with --expect daemon (got %s)" % (where, raw, g[0]))
            return
        if not stops:
            bad.append(nostop)
            return
        counts["named"] += 1

    def scan(rel, n, cmd, braced=False, top=None):
        """braced: cmd is the one line of PKGBUILD's brace group
        (`{` on the line before, `} || <var>=$?` on the line after)."""
        top = top or cmd
        for sub in backticks(cmd):
            if "cargo" in sub:
                scan(rel, n, sub, False, top)
        try:
            toks = tokens(cmd)
        except ValueError:
            if re.search(r"cargo\s+build", cmd) and (any(d in cmd for d in DAEMONISH) or "$" in cmd):
                bad.append("%s:%d: unknown: can't read `%s` (unbalanced quotes) and it may run cargo build" % (rel, n, cmd))
            return
        segs = list(segments(toks))
        for k, (sep, seg) in enumerate(segs):
            # A brace group's `{` is no command: `{ cargo build ...; } || rc=$?`;
            # nor are `if`, `then`, `!` ... before one.
            seg = bare(seg)
            # Commands inside other words or strings: $( ), backticks,
            # `sh -c '...'` and `eval ...`, each read as its own line (a
            # guard outside them is no guard for a build inside).
            for t in seg:
                for sub in inner_substitutions(t):
                    if "cargo" in sub:
                        scan(rel, n, sub, False, top)
            inner = shell_c(seg)
            if inner is not None:
                if "cargo" in inner:
                    scan(rel, n, inner, False, top)
                continue
            if seg[:1] == ["eval"]:
                if "cargo" in " ".join(seg[1:]):
                    scan(rel, n, " ".join(seg[1:]), False, top)
                continue
            if not seg or seg[0] in MESSAGE:
                continue
            for i in range(len(seg)):
                cb = cargo_build_at(seg, i)
                if cb is None:
                    continue
                pre, after = cb
                rest = seg[after:]
                if is_release(rest):
                    release_files.add(rel)
                if any("RUSTC_BOOTSTRAP" in a for a in seg) and (rel, top) != BOOTSTRAP_ALLOWED:
                    bad.append("%s:%d: `%s` runs cargo build with RUSTC_BOOTSTRAP: allowed only in the guard's own resolution query" % (rel, n, " ".join(seg)))
                # The guard: the command right before, joined by `&&` alone,
                # and not itself behind `||` or `|`.
                # The guard starts its list (after nothing, `;` or `&&`): never
                # behind `||`, `|` or a parenthesis.
                guard = None
                if sep == "&&" and k > 0:
                    gsep, gseg = segs[k - 1]
                    g = guard_of(bare(gseg, guard=True))
                    if g and gsep in ("", ";", "&&"):
                        guard = g
                # ... and the build is followed by `|| exit N` or
                # `|| return N`, N a literal non-zero status (never 0, a
                # variable, or inside a subshell).
                nxt = segs[k + 1] if k + 1 < len(segs) else None
                stops = braced or bool(nxt and nxt[0] == "||" and nxt[1][:1] in (["exit"], ["return"])
                                       and len(nxt[1]) >= 2 and re.match(r"^[0-9]+$", nxt[1][1])
                                       and int(nxt[1][1]) % 256 != 0)
                classify(rel, n, " ".join(seg), rest, guard, stops, pre)
                break

    for rel in files:
        if exempt(rel):
            continue
        lines = logical_lines((root / rel).read_text(errors="replace"))
        for k, (n, c) in enumerate(lines):
            if "cargo" not in c.lower():
                continue
            braced = rel == "packaging/arch/PKGBUILD" and k > 0 and lines[k - 1][1] == "{" \
                and k + 1 < len(lines) and re.match(r"^\} \|\| [A-Za-z_][A-Za-z0-9_]*=\$\?$", lines[k + 1][1]) is not None
            scan(rel, n, c, braced)
    # RUSTC_BOOTSTRAP set for a whole script (or a workflow's env) that runs
    # a release build would reach that build.
    allowed_seen = False
    for rel in files:
        if exempt(rel):
            continue
        for n, c in logical_lines((root / rel).read_text(errors="replace")):
            if "RUSTC_BOOTSTRAP" not in c:
                continue
            if (rel, c) == BOOTSTRAP_ALLOWED:
                allowed_seen = True
                continue
            if rel not in release_files:
                continue
            try:
                toks = tokens(c)
            except ValueError:
                toks = c.split()
            standalone = any(seg and all(re.match(r"^[A-Za-z_][A-Za-z0-9_]*=", t) for t in seg) and any(t.startswith("RUSTC_BOOTSTRAP=") for t in seg)
                             for _sep, seg in segments(toks))
            if re.search(r"\b(export|declare\s+-x|typeset\s+-x)\b.*\bRUSTC_BOOTSTRAP\b", c) or standalone \
                    or re.match(r"^-?\s*RUSTC_BOOTSTRAP\s*:", c):
                bad.append("%s:%d: RUSTC_BOOTSTRAP is set for a script that runs a release build (`%s`): allowed only in the guard's own resolution query" % (rel, n, c))
    if not allowed_seen:
        bad.append("scripts/ci/pane-dep-guard.sh: its resolution query (the one allowed RUSTC_BOOTSTRAP) is not the line this check names; update BOOTSTRAP_ALLOWED with it, and only it")
    for b in bad:
        print("pane-dep-guard calls: " + b, file=sys.stderr)
    if bad:
        return 1
    if counts["workspace"] == 0 or counts["named"] == 0 or counts["array"] == 0:
        print("pane-dep-guard calls: found %s; expected the workspace, the -p k2-daemon and the macOS array release builds" % counts, file=sys.stderr)
        return 1
    print("pane-dep-guard calls: %d tracked scripts read; release builds: %d workspace form, %d -p k2-daemon, %d macOS array, %d -p k2-node alone; %d debug or test builds; each release build of k2-daemon guarded by release with the same arguments; RUSTC_BOOTSTRAP only in the guard's own resolution query"
          % (len(files), counts["workspace"], counts["named"], counts["array"], counts["node"], counts["debug"]))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
