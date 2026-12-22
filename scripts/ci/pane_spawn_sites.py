#!/usr/bin/env python3
"""pane_spawn_sites.py: every PTY spawn site in k2-core and k2-daemon is on
the checked-in list with a verdict (§3.4; S8b).

    pane_spawn_sites.py [--root DIR] [--list FILE] check
    pane_spawn_sites.py [--root DIR] found        print what the walk finds

The walk reads every `.rs` file under crates/k2-core/src and
crates/k2-daemon/src, at any depth (not the route policy's one-level list),
and finds these call shapes:

  - the choke point: `DaemonPtySession::spawn(`;
  - the doors: `spawn_agent_session_v2_<anything>(`, `spawn_session(`,
    `spawn_session_locked(`, `handle_v2_spawn<anything>(`;
  - the legacy manager: `create_with_env(`, and `.create(` in a file that
    names the manager (`terminal::shared(` or `TerminalManager`), but not
    `.create(true)` or `.create(false)` (a file's open options);
  - the manager called by its path: `TerminalManager::create(`;
  - the layer below, as a second net: `tty::new(`, `Request::Spawn`,
    `SandboxBackend::spawn(` called by its path, and `libc::openpty(`;
  - kessel-term (S6): `DaemonPtySession::spawn_kessel(` and the layer
    below it, `kessel_term::Session::spawn(` written by its path.

A definition (`fn spawn_session(`) is not a call. Comments, doc lines and
string literals are skipped. Test code is listed with the verdict `test`
(a `*_tests.rs` file, a `tests.rs`, a `tests/` folder, a module or function
under `#[cfg(test)]`/`#[test]`, or a file included as one), so the list
shows it and a new one is still caught.

Each site is keyed by file, enclosing function and shape, never by line, so
an edit elsewhere in the file never churns the list, and counted: a second
call of the same shape in a listed function fails until the list says so.
The list's lines are

    <verdict> <file> <function> <shape> [xN]  # note

(`xN`: N calls of that shape in that function; absent means one).

with one of these verdicts:
  rewrite  the site's launches reach the choke point, which decides;
  never    never rewritten (its door says not an agent launch, or it is
           no launch at all);
  test     test code;
  bypass   the one named bypass: the legacy `POST /cli/terminal/create`
           (`terminal_lifecycle_routes.rs`, `handle_create`) and the
           manager behind it. It never gets the pane.

`check` fails on a site the walk finds that the list doesn't have (a new
spawn site must be classified), on a call count that differs from the
list's, on a listed site the walk doesn't find (the list must follow the
code), on a bad line, and where the code contradicts a verdict:
  - a `rewrite` call of the choke point in a function that gives no door's
    word (`for_door_a`, `for_door_b`);
  - a `never` site in a function that does (`for_door_*`, `PaneLaunch`);
  - a `bypass` outside the legacy route, its manager and the dead tombstone;
  - any caller of the dead `wake_prompts::spawn_wake_headless` (listed
    `bypass`: it would bypass the choke point if it ran again).

**Known gaps** (the code, not this list, is the real guard: only the two
doors build a `PaneLaunch`, and the default is none):
  - a function passed as a value, with no parenthesis after its name
    (`map(spawn_session)`), or a call a macro builds;
  - a renamed import (`use … as other`) or a re-export under another name;
  - a new PTY layer that is none of `tty::new`, `Request::Spawn` and
    `kessel_term::Session::spawn` (or kessel-term's spawn not by its path);
  - a crate outside the two walked (src-tauri, a new crate);
  - `.create(` on the legacy manager in a file that never writes
    `terminal::shared(` or `TerminalManager`;
  - a `rewrite` site's verdict is checked only for the choke-point call
    itself; a door call's verdict is a reading of the door.
Keep spawn calls plain.
"""

import os
import re
import sys

DIRS = ["crates/k2-core/src", "crates/k2-daemon/src"]
DEFAULT_LIST = "scripts/ci/pane-spawn-sites.txt"
VERDICTS = {"rewrite", "never", "test", "bypass"}
# The bypass may only be the legacy route and the manager behind it.
BYPASS_FILES = {
    "crates/k2-daemon/src/terminal_lifecycle_routes.rs",
    "crates/k2-core/src/terminal/alacritty_backend.rs",
    # The dead tombstone below (DEAD): listed bypass, and no caller allowed.
    "crates/k2-core/src/workspace/wake_prompts.rs",
}
# Dead functions that would bypass the choke point if called again: the
# check fails on any caller (a path naming it, a glob import of its module,
# or a bare call in its own crate).
DEAD = [("crates/k2-core/src/workspace/wake_prompts.rs", "spawn_wake_headless")]
# A door's word: what makes a choke-point call an agent launch.
DOOR_WORD = re.compile(r"\bfor_door_[ab]\b|\bPaneLaunch\b")

SHAPES = [
    ("DaemonPtySession::spawn", re.compile(r"\bDaemonPtySession\s*::\s*spawn\s*\(")),
    ("spawn_agent_session_v2_*", re.compile(r"(?<![\w])spawn_agent_session_v2_\w*\s*\(")),
    ("spawn_session", re.compile(r"(?<![\w])spawn_session\s*\(")),
    ("spawn_session_locked", re.compile(r"(?<![\w])spawn_session_locked\s*\(")),
    ("handle_v2_spawn*", re.compile(r"(?<![\w])handle_v2_spawn\w*\s*\(")),
    ("create_with_env", re.compile(r"(?<![\w])create_with_env\s*\(")),
    # Not `OpenOptions::create(true)`.
    (".create", re.compile(r"\.\s*create\s*\((?!\s*(?:true|false)\s*\))")),
    ("tty::new", re.compile(r"\btty\s*::\s*new\s*\(")),
    ("Request::Spawn", re.compile(r"\bRequest\s*::\s*Spawn\b")),
    ("TerminalManager::create", re.compile(r"\bTerminalManager\s*::\s*create\s*\(")),
    ("SandboxBackend::spawn", re.compile(r"\bSandboxBackend\s*::\s*spawn\s*\(")),
    ("libc::openpty", re.compile(r"\blibc\s*::\s*openpty\s*\(")),
    # kessel-term (last, so the index the cheap first look uses for
    # `.create` stays put): the new engine's start (a plain session only),
    # and the kessel-term PTY layer below it.
    ("DaemonPtySession::spawn_kessel", re.compile(r"\bDaemonPtySession\s*::\s*spawn_kessel\s*\(")),
    ("kessel_term::Session::spawn", re.compile(r"\bkessel_term\s*::\s*Session\s*::\s*spawn\s*\(")),
]
MANAGER_FILE = re.compile(r"terminal::shared\s*\(|\bTerminalManager\b")
ANY_SHAPE = re.compile(r"DaemonPtySession|kessel_term|spawn_agent_session_v2_|spawn_session|handle_v2_spawn|create_with_env|tty\s*::\s*new|Request\s*::\s*Spawn|TerminalManager\s*::\s*create|SandboxBackend\s*::\s*spawn|openpty")


def starts_word(src, i):
    """No identifier character just before offset `i`."""
    return i == 0 or not (src[i - 1].isalnum() or src[i - 1] == "_")


def strip(src):
    """`src` with comments and string and char literals blanked (newlines
    kept, so offsets and line numbers hold)."""
    out = []
    i, n = 0, len(src)
    while i < n:
        c = src[i]
        if src.startswith("//", i):
            j = src.find("\n", i)
            j = n if j < 0 else j
            out.append(" " * (j - i))
            i = j
        elif src.startswith("/*", i):
            depth, j = 1, i + 2
            while j < n and depth:
                if src.startswith("/*", j):
                    depth, j = depth + 1, j + 2
                elif src.startswith("*/", j):
                    depth, j = depth - 1, j + 2
                else:
                    j += 1
            out.append(re.sub(r"[^\n]", " ", src[i:j]))
            i = j
        elif c == "r" and re.match(r'r#*"', src[i:i + 260]) and starts_word(src, i if i == 0 or src[i - 1] != "b" else i - 1):
            m = re.match(r'r(#*)"', src[i:])
            close = '"' + m.group(1)
            j = src.find(close, i + len(m.group(0)))
            j = n if j < 0 else j + len(close)
            out.append(re.sub(r"[^\n]", " ", src[i:j]))
            i = j
        elif c == "b" and i + 1 < n and src[i + 1] in "\"r" and starts_word(src, i):
            out.append(" ")
            i += 1
        elif c == '"':
            j = i + 1
            while j < n and src[j] != '"':
                j += 2 if src[j] == "\\" else 1
            j = min(j + 1, n)
            out.append(re.sub(r"[^\n]", " ", src[i:j]))
            i = j
        elif c == "'":
            # A char literal ('x', '\n', '\''), else a lifetime ('a).
            m = re.match(r"'(\\.[^']*|[^\\'])'", src[i:i + 12])
            if m:
                out.append(" " * len(m.group(0)))
                i += len(m.group(0))
            else:
                out.append(c)
                i += 1
        else:
            out.append(c)
            i += 1
    return "".join(out)


FN = re.compile(r"\bfn\s+([A-Za-z_]\w*)")
MOD = re.compile(r"\bmod\s+([A-Za-z_]\w*)\s*\{")
TEST_ATTR = re.compile(r"#\s*\[\s*(?:test|tokio::test[^\]]*)\s*\]")
CFG_ATTR = re.compile(r"#\s*\[\s*cfg\s*\((.*)\)\s*\]")


def cfg_test_only(pred):
    """Is a `cfg(...)` predicate false in every build without `test`?
    Three-valued: `test` is false, every other leaf may be either."""
    toks = re.findall(r"\w+|[(),=]|\"[^\"]*\"", pred)
    pos = 0

    def expr():
        nonlocal pos
        name = toks[pos]
        pos += 1
        if name in ("all", "any", "not") and pos < len(toks) and toks[pos] == "(":
            pos += 1
            vals = []
            while toks[pos] != ")":
                vals.append(expr())
                if toks[pos] == ",":
                    pos += 1
            pos += 1
            if name == "not":
                v = vals[0]
                return {"F": "T", "T": "F"}.get(v, "M")
            if name == "all":
                return "F" if "F" in vals else ("T" if all(v == "T" for v in vals) else "M")
            return "T" if "T" in vals else ("F" if all(v == "F" for v in vals) else "M")
        if pos < len(toks) and toks[pos] == "=":
            # `key = "value"`: the value is a string the caller may have
            # blanked, so skip a value token only when there is one.
            pos += 1
            if pos < len(toks) and toks[pos] not in (")", ","):
                pos += 1
            return "M"
        return "F" if name == "test" else "M"

    try:
        return expr() == "F"
    except (IndexError, KeyError):
        return False


def attrs_test_only(attrs):
    if TEST_ATTR.search(attrs):
        return True
    return any(cfg_test_only(m.group(1)) for m in CFG_ATTR.finditer(attrs))


def scopes(code):
    """For each `{` at offset o: (kind, name, test) for the item it opens,
    when it opens a `fn` or a `mod`. Kind is "fn", "mod" or None."""
    marks = {}
    for rx, kind in ((FN, "fn"), (MOD, "mod")):
        for m in rx.finditer(code):
            # The body's `{`: the first one after the signature at depth 0
            # of parentheses and angle-free brackets; a `;` first means a
            # declaration with no body (a trait method, `mod x;`).
            j, paren = m.end(), 0
            if kind == "mod":
                # MOD's match ends on the body's own `{`.
                j = m.end() - 1
            while kind == "fn" and j < len(code):
                ch = code[j]
                if ch in "([":
                    paren += 1
                elif ch in ")]":
                    paren -= 1
                elif paren == 0 and ch == ";":
                    j = -1
                    break
                elif paren == 0 and ch == "{":
                    break
                j += 1
            if j < 0 or j >= len(code):
                continue
            head = code[max(0, m.start() - 400):m.start()]
            # Attributes directly above the item (only attributes, visibility
            # and whitespace between them and the keyword).
            attrs = re.search(r"((?:#\s*\[[^\]]*\]\s*)*)(?:pub(?:\s*\([^)]*\))?\s+)?(?:(?:async|const|unsafe|extern\s*\"[^\"]*\")\s+)*$", head)
            test = bool(attrs and attrs_test_only(attrs.group(1)))
            marks[j] = (kind, m.group(1), test)
    return marks


def test_module_files(root, files):
    """Files included as test modules: `#[cfg(test)] … mod x;` (with or
    without `#[path = "…"]`) resolved against the declaring file."""
    out = set()
    for rel in files:
        src = open(os.path.join(root, rel), encoding="utf-8", errors="replace").read()
        # Found in the stripped text (a commented-out `mod` is none); the
        # attributes are read from the source at the same offsets, since
        # stripping blanks the `path = "…"` string.
        for m in re.finditer(r"((?:#\s*\[[^\]]*\]\s*)+)(?:pub(?:\s*\([^)]*\))?\s+)?mod\s+(\w+)\s*;", strip(src)):
            attrs, name = src[m.start(1):m.end(1)], m.group(2)
            if not attrs_test_only(attrs):
                continue
            here = os.path.dirname(rel)
            p = re.search(r'path\s*=\s*"([^"]+)"', attrs)
            base = os.path.basename(rel)
            if p:
                cand = [os.path.normpath(os.path.join(here, p.group(1)))]
            else:
                stem = os.path.splitext(base)[0]
                sub = here if stem in ("mod", "lib", "main") else os.path.join(here, stem)
                cand = [os.path.join(sub, name + ".rs"), os.path.join(sub, name, "mod.rs")]
            for c in cand:
                if c in files:
                    out.add(c)
                    if c.endswith("/mod.rs"):
                        d = os.path.dirname(c) + "/"
                        out.update(f for f in files if f.startswith(d))
    return out


def is_test_path(rel):
    base = os.path.basename(rel)
    return base.endswith("_tests.rs") or base == "tests.rs" or "/tests/" in rel


def walk(root):
    """Every site: (file, function, shape) -> {"test", "count", "body"}, the
    enclosing function's stripped text in "body" (for the verdict checks);
    and the code of every walked file (for the dead-function check)."""
    files = []
    for d in DIRS:
        for dp, _, fs in os.walk(os.path.join(root, d)):
            for f in fs:
                if f.endswith(".rs"):
                    files.append(os.path.relpath(os.path.join(dp, f), root).replace(os.sep, "/"))
    files.sort()
    test_files = test_module_files(root, set(files))
    sites, codes = {}, {}
    for rel in files:
        raw = open(os.path.join(root, rel), encoding="utf-8", errors="replace").read()
        dead_name = any(re.search(rf"\b{fn}\b", raw) for _, fn in DEAD)
        # A cheap first look: most files name no spawn shape at all.
        if not dead_name and not ANY_SHAPE.search(raw) and not (MANAGER_FILE.search(raw) and SHAPES[6][1].search(raw)):
            continue
        code = strip(raw)
        codes[rel] = code
        manager = bool(MANAGER_FILE.search(code))
        marks = scopes(code)
        file_test = is_test_path(rel) or rel in test_files
        events = []
        for name, rx in SHAPES:
            if name == ".create" and not manager:
                continue
            for m in rx.finditer(code):
                pre = code[max(0, m.start() - 12):m.start()]
                if re.search(r"\bfn\s+$", pre):
                    continue
                events.append((m.start(), name))
        if not events:
            continue
        events.sort()
        # Each brace's partner, so a function's body can be read whole.
        close_of, opens = {}, []
        for off, ch in enumerate(code):
            if ch == "{":
                opens.append(off)
            elif ch == "}" and opens:
                close_of[opens.pop()] = off
        stack, ei = [], 0
        for off, ch in enumerate(code):
            while ei < len(events) and events[ei][0] == off:
                shape = events[ei][1]
                fns = [x for x in stack if x[0][0] == "fn"]
                if fns:
                    (_, func, _), at = fns[-1]
                    body = code[at:close_of.get(at, len(code))]
                else:
                    func, body = "<top>", ""
                test = file_test or any(x[0][2] for x in stack)
                # A test site only when every call under that key is in
                # test code: a test fn named like a production one never
                # masks the production call.
                site = sites.setdefault((rel, func, shape), {"test": test, "count": 0, "body": body})
                site["test"] = site["test"] and test
                site["count"] += 1
                ei += 1
            if ch == "{":
                stack.append((marks.get(off, (None, None, False)), off))
            elif ch == "}" and stack:
                stack.pop()
        while ei < len(events):
            site = sites.setdefault((rel, "<top>", events[ei][1]), {"test": file_test, "count": 0, "body": ""})
            site["count"] += 1
            ei += 1
    return sites, codes


def read_list(path):
    entries, errors = {}, []
    for n, line in enumerate(open(path, encoding="utf-8"), 1):
        body = line.split("#", 1)[0].strip()
        if not body:
            continue
        parts = body.split()
        count = 1
        if len(parts) == 5 and re.fullmatch(r"x[1-9][0-9]*", parts[4]):
            count = int(parts[4][1:])
            parts = parts[:4]
        if len(parts) != 4 or parts[0] not in VERDICTS:
            errors.append(f"{path}:{n}: want '<verdict> <file> <function> <shape> [xN]' with a verdict of {sorted(VERDICTS)}: {line.rstrip()}")
            continue
        v, f, fn, shape = parts
        key = (f, fn, shape)
        if key in entries:
            errors.append(f"{path}:{n}: listed twice: {f} {fn} {shape}")
        entries[key] = (v, count)
    return entries, errors


def verdict_problems(key, verdict, site):
    """What the code says against a site's verdict, where it can say it."""
    f, fn, shape = key
    body = site["body"]
    out = []
    if verdict == "rewrite" and shape == "DaemonPtySession::spawn" and not DOOR_WORD.search(body):
        out.append(f"{f} {fn} {shape}: listed rewrite, but the function gives no door's word (for_door_a / for_door_b): a choke-point call that never marks an agent launch is `never`")
    if verdict == "never" and DOOR_WORD.search(body):
        out.append(f"{f} {fn} {shape}: listed never, but the function gives a door's word (for_door_* / PaneLaunch): it can reach the pane")
    if verdict == "bypass" and f not in BYPASS_FILES:
        out.append(f"{f} {fn} {shape}: the one bypass is the legacy /cli/terminal/create and its manager (and the dead tombstone)")
    return out


def dead_callers(codes):
    """Calls of a dead function that would bypass the choke point."""
    out = []
    for home, fn in DEAD:
        crate = home.split("/src/")[0] + "/src/"
        path = re.compile(rf"\bwake_prompts\s*::\s*(?:{fn}\b|\*|\{{[^}}]*\b{fn}\b)")
        bare = re.compile(rf"(?<![\w:]){fn}\s*\(")
        for rel, code in sorted(codes.items()):
            for m in path.finditer(code):
                out.append(f"{rel}:{code[:m.start()].count(chr(10)) + 1}: names the dead {home} {fn}; it would bypass the choke point: delete it, or route the caller through a door")
            if rel.startswith(crate):
                for m in bare.finditer(code):
                    if re.search(r"\bfn\s+$", code[max(0, m.start() - 12):m.start()]):
                        continue
                    out.append(f"{rel}:{code[:m.start()].count(chr(10)) + 1}: calls the dead {home} {fn}; it would bypass the choke point")
    return out


def main(argv):
    root, lst, args = os.getcwd(), None, []
    it = iter(argv)
    for a in it:
        if a == "--root":
            root = next(it)
        elif a == "--list":
            lst = next(it)
        else:
            args.append(a)
    lst = lst or os.path.join(root, DEFAULT_LIST)
    cmd = args[0] if args else "check"
    sites, codes = walk(root)
    if cmd == "found":
        for (f, fn, shape), site in sorted(sites.items()):
            n = f" x{site['count']}" if site["count"] > 1 else ""
            print(f"{'test' if site['test'] else '?':8} {f} {fn} {shape}{n}")
        return 0
    if cmd != "check":
        print(f"pane_spawn_sites: unknown command {cmd!r} (check, found)", file=sys.stderr)
        return 2
    entries, errors = read_list(lst)
    for key, site in sorted(sites.items()):
        f, fn, shape = key
        listed = entries.get(key)
        if listed is None:
            want = "test" if site["test"] else "rewrite|never|bypass"
            errors.append(f"new spawn site, not on the list: {f} {fn} {shape} (classify it: {want})")
            continue
        v, count = listed
        if site["count"] != count:
            errors.append(f"{f} {fn} {shape}: {site['count']} call(s) of this shape, listed as {count}: list each call (xN), after reading the new one")
        if site["test"] and v != "test":
            errors.append(f"{f} {fn} {shape}: test code, listed as {v}")
        elif not site["test"] and v == "test":
            errors.append(f"{f} {fn} {shape}: listed as test, but it is not test code")
        else:
            errors.extend(verdict_problems(key, v, site))
    for key, (v, _) in sorted(entries.items()):
        f, fn, shape = key
        if key not in sites:
            errors.append(f"listed but not found (the list must follow the code): {v} {f} {fn} {shape}")
    errors.extend(dead_callers(codes))
    if errors:
        for e in errors:
            print(f"pane spawn sites: {e}", file=sys.stderr)
        print(f"pane spawn sites: FAILED ({len(errors)} problem(s); {len(sites)} site(s) found, {len(entries)} listed)", file=sys.stderr)
        return 1
    counts = {}
    for v, _ in entries.values():
        counts[v] = counts.get(v, 0) + 1
    print("pane spawn sites: ok, " + ", ".join(f"{counts.get(v, 0)} {v}" for v in ("rewrite", "never", "test", "bypass")))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
