#!/usr/bin/env bash
# Every Python the shell command starts goes through its python3()
# (cli/src/prelude.sh), which adds -I: its own modules and settings. This
# walks cli/src for a call that goes around it (`command python3`,
# `exec python3`, `env … python3`, a path to it, another name for it, a
# variable that holds it, an eval, a script for another shell, which hasn't
# the function), and the scripts people get from us for one without -I.
# Comments are left out.
#
# No server, no build. Run with: bash tests/cli/python_own_path_lint.sh
# bash-only: reads the bash CLI's parts as text.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
command -v python3 >/dev/null || { echo "FAIL: python3 is required" >&2; exit 1; }
python3 -I -B - "$ROOT" <<'PY'
import glob, os, re, sys
root = sys.argv[1]

# What else runs on somebody's computer: file, each python3 with -I.
SHIPPED = ["crates/k2-core/src/app_templates/ci.rs", "scripts/bootstrap-k2-dedicated.sh", "scripts/provision-k2-server.sh",
           "scripts/provision-k5-server.sh", "scripts/k2-successor.sh", "scripts/install-daemon.sh", "scripts/install-root-helper.sh",
           "scripts/install-mail-helper.sh", "scripts/node/join.sh", "scripts/node/install-node-linux.sh", "scripts/node/install-node-macos.sh"]
# A word that starts a program itself, so that a shell function isn't asked.
AROUND = re.compile(r"""(?x)
    (?: \b(?:command|exec|env|xargs|nohup|sudo|setsid|nice|time|timeout) \b (?:\s+(?:-\S+(?:\s+[^\s|;&]+)?|\d+[smh]?|[A-Za-z_]\w*=\S*))* \s+ (?:\S*/)? python[\d.]* (?=[\s"']) )
  | (?: (?<![\w.]) (?:/[\w.-]+)+ /python[\d.]* (?=[\s"']) )
  | (?: \b(?:bash|sh|zsh)\s+(?:-\S+\s+(?:pipefail\s+)?)*-\w*c\s+["'][^"']*\bpython[\d.]*\b )
  | (?: (?:^|[|;&({]\s*|\$\(|\b(?:then|do|else)\s+)\s* (?:[A-Za-z_]\w*=\S*\s+)* (?:python|python[\d.]*\.\d+|python2|pypy[\d.]*|py) (?=\s+[-<"']) )
  | (?: \b\w+\+?=\(?\s*["']? (?:[\w./$\{\}-]*/)? (?:python[\d.]*|pypy[\d.]*|py) (?=["'\s;)]|$) )
  | (?: \bfor\s+\w+\s+in\b(?:(?!\$\().)*\bpython )
  | (?: \beval\b.*\bpython )
  | (?: (?<!--\ )\b(?:bash|sh|zsh)\s+(?:-\S+\s+(?:pipefail\s+)?)*-\w*c\s+["']?\$ )
  | (?: \benv\s[^|;&]*(?:-S|--split-string)[\s=]*["']?[^"'|;&]*\bpython )
  | (?: \bpython3\s*\(\) | \b(?:unset|alias|unalias)\b.*\bpython )
""")
LOOKED_UP = re.compile(r"""=["']?(?:\$\(|`)\s*(?:command\s+-[vV]|type\s+-\w+|which|hash\s+-t)\s+python""")
# A script written out for another shell: what it is read by, or its first line.
FED = re.compile(r"""\b(?:bash|sh|zsh)\b[^|;#]*<<-?\s*["']?(\w+)""")
HERE = re.compile(r"""<<-?\s*["']?(\w+)""")
BARE = re.compile(r"""(?:^\s*|[|;&({`]\s*|\b(?:then|do|else|if|while|exec|command|sudo)\s+|\w=\S*\s+)(?:/[\w./-]+/)?python[\d.]*\s+(?!-I\b|-[vV]\b|--version\b|is\b)[-<"'$/\w.]""")

def around(line):
    code = re.sub(r"(^|\s)#\s.*$", "", line)
    return bool(LOOKED_UP.search(code) or AROUND.search(re.sub(r"\bcommand -[vV] python3?\b", "", code)))

def calls(text):
    """(line number, line) of each call that goes around the function."""
    lines, end, script = text.split("\n"), None, False
    for i, line in enumerate(lines, 1):
        if end:
            if line.strip() == end:
                end = None
            elif script and BARE.search(re.sub(r"(^|\s)#\s.*$", "", line)):
                yield i, line.strip()
                continue
        elif HERE.search(line) and not line.lstrip().startswith("#"):
            fed = FED.search(line)
            end = (fed or HERE.search(line)).group(1)
            script = bool(fed) or bool(re.match(r"#!.*sh\b", lines[i] if i < len(lines) else ""))
        if around(line):
            yield i, line.strip()

for text, want in [("command python3 -c 'x'", 1), ("exec python3 - <<'PY'", 1), ("env -i A=b python3 -c x", 1), ("timeout 5 python3 -c x", 1),
                   ("/usr/bin/python3 -c x", 1), ("x | xargs python3 -c x", 1), ("bash -c 'python3 -c x'", 1), ("a | python -c x", 1),
                   ('py="$(command -v python3)"; "$py" -c x', 1), ("PY=python3", 1), ("local -a py=(python3 -c)", 1), ("for p in python3 python; do", 1),
                   ("python3.12 -c x", 1), ("f() { python -c x; }", 1), ("py -3 -c x", 1), ("eval \"python3 -c x\"", 1), ("python3() { x; }", 1), ("unset -f python3", 1),
                   ('bash -c "$cmd"', 1), ("env -u FOO python3 -c x", 1), ("nice -n 10 python3 -c x", 1), ("env -C /tmp python3 -c x", 1), ("env -S 'python3 -c x'", 1), ("sudo -u root python3 -c x", 1), ("xargs -I {} python3 {}", 1),
                   ("exec -a py python3 -c x", 1), ("command python3.12 -c x", 1), ("/usr/bin/python3.12 x.py", 1), ("bash -euo pipefail -c 'python3 -c x'", 1), ('bash -eu -o pipefail -c "$cmd"', 1), ("env -i A=1 B=2 C=3 D=4 E=5 python3 -c x", 1), ('run -- sh -c "$script"', 0),
                   ("python3 -c 'x'", 0), ("A=b python3 - <<'PY'", 0), ("command -v python3 >/dev/null", 0), ("# command python3", 0), ("x | python3 -m json.tool", 0)]:
    if around(text) != bool(want):
        sys.exit("FAIL: the check itself: %r" % text)
for text, want in [("bash <<'SH'\npython3 -c x\nSH", 1), ("cat >f <<'SH'\n#!/usr/bin/env bash\npython3 -c x\nSH", 1), ("cat <<'X'\npython3 -c x\nX\npython3 -c x", 0)]:
    if len(list(calls(text))) != want:
        sys.exit("FAIL: the check itself: %r" % text)
for text, want in [("python3 -c x", 1), ("python3 - <<'PY'", 1), ("python3 x.py", 1), ("python3 /tmp/a.py", 1), ("python3 $SCRIPT", 1), ("A=b python3.12 -c x", 1), ("v=$(python3 -c x)", 1), ("python3 -I -c x", 0), ('echo "python3 is needed"', 0), ("command -v python3 >/dev/null", 0)]:
    if bool(BARE.search(text)) != bool(want):
        sys.exit("FAIL: the check itself: %r" % text)

bad = []
files = sorted(glob.glob(os.path.join(root, "cli/src/**/*.sh"), recursive=True))
if len(files) < 150:
    sys.exit("FAIL: only %d parts of cli/k2 found" % len(files))
for f in files:
    rel = os.path.relpath(f, root).replace(os.sep, "/")
    with open(f, encoding="utf-8") as fh:
        bad += [(rel, i, line) for i, line in calls(fh.read())]
# The function itself, and the search for a Python on Windows.
own = [b for b in bad if b[0] == "cli/src/prelude.sh"]
bad = [b for b in bad if b[0] != "cli/src/prelude.sh"]
if len(own) != 6 or sum("-I" in b[2] for b in own) != 3:
    bad += own
for rel in SHIPPED:
    for i, line in enumerate(open(os.path.join(root, rel), encoding="utf-8"), 1):
        if BARE.search(re.sub(r"(^|\s)(#|//)\s.*$", "", line)):
            bad.append((rel, i, line.strip()))
# k5's own start of a Python.
for f in glob.glob(os.path.join(root, "crates/k5-cli/src/**/*.rs"), recursive=True):
    rel = os.path.relpath(f, root).replace(os.sep, "/")
    body = re.split(r"(?m)^#\[cfg\((?:all\()?test", open(f, encoding="utf-8").read())[0]
    if rel.endswith("/tests.rs"):
        continue
    for m in re.finditer(r'Command::new\("python3?"\)', body):
        if '"-I"' not in body[m.end():m.end() + 120]:
            bad.append((rel, body[:m.start()].count("\n") + 1, m.group(0)))
if bad:
    print("FAIL: python_own_path_lint: start Python as `python3 …` in cli/src (its function adds -I), and with -I elsewhere:", file=sys.stderr)
    for rel, i, line in bad:
        print("  %s:%d: %s" % (rel, i, line[:140]), file=sys.stderr)
    sys.exit(1)
print("python_own_path_lint: every Python of the shell command starts with -I (%d files read)" % (len(files) + len(SHIPPED)))
PY
