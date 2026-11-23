#!/usr/bin/env python3
"""Fetch the upstream licence files of the crates that ship none, once, and
write them where the generator reads them (scripts/notices/clarify).
The files come from the commit each package was
published from (the sha1 in its .cargo_vcs_info.json), else from the
release's tag, and that commit is recorded. The build itself never
fetches: these files are checked in.

  clarify.py <plan.json> <clarify dir>

plan.json is what `notices.py merge --plan` writes. For each crate it
takes, from the upstream repository at that commit, every licence,
copyright and NOTICE file in the package's folder (path_in_vcs) and in
each folder above it up to the repository's root. A crate whose upstream
has none gets a SOURCE.toml with no file and a note: the generator then
lists it under its no-copyright option or with its Cargo authors, and says
so in its report. Public repositories only (no credential is ever asked
for: GIT_TERMINAL_PROMPT=0). A crate already in <clarify dir> is kept.

Exit 1 when a crate's repository can't be read at a recorded commit or
tag; nothing for that crate is written.
"""

import hashlib
import json
import os
import pathlib
import re
import subprocess
import sys
import tempfile

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import notices  # noqa: E402

ENV = dict(os.environ, GIT_TERMINAL_PROMPT="0", GIT_ASKPASS="/bin/false")


def git(args, cwd=None, check=True):
    r = subprocess.run(["git", *args], cwd=cwd, env=ENV, capture_output=True, text=True, timeout=300)
    if check and r.returncode != 0:
        raise RuntimeError(f"git {' '.join(args)}: {r.stderr.strip()[:300]}")
    return r


def repo_url(entry):
    url = entry.get("repository") or entry.get("homepage") or ""
    url = url.strip()
    # A manifest's http:// link to a public host is read over https.
    url = re.sub(r"^http://(github\.com|gitlab\.com|codeberg\.org|bitbucket\.org)/", r"https://\1/", url)
    m = re.match(r"^(https://(?:github\.com|gitlab\.com|codeberg\.org|bitbucket\.org)/[^/]+/[^/#?]+)", url)
    if m:
        url = m.group(1)
    url = re.sub(r"\.git$", "", url.rstrip("/"))
    if not url.startswith("https://"):
        return None
    return url + ".git" if "github.com" in url or "gitlab.com" in url or "codeberg.org" in url else url


def find_commit(url, entry):
    """(commit, where it came from), or (None, why)."""
    if entry.get("sha1"):
        return entry["sha1"], "the package's .cargo_vcs_info.json"
    r = git(["ls-remote", "--tags", url], check=False)
    if r.returncode != 0:
        return None, f"ls-remote failed: {r.stderr.strip()[:200]}"
    refs = {}
    for line in r.stdout.splitlines():
        sha, ref = line.split("\t")
        refs[ref] = sha
    v, name = entry["version"], entry["crate"]
    for tag in (f"v{v}", v, f"{name}-v{v}", f"{name}-{v}", f"{name}@{v}", f"{name}_v{v}"):
        for ref in (f"refs/tags/{tag}^{{}}", f"refs/tags/{tag}"):
            if ref in refs:
                return refs[ref], f"the tag {tag}"
    return None, "no .cargo_vcs_info.json and no release tag found"


def fetch(entry, out_root):
    name, version = entry["crate"], entry["version"]
    d = out_root / f"{name}@{version}"
    if (d / "SOURCE.toml").is_file():
        return f"{name} {version}: kept (already checked in)"
    url = repo_url(entry)
    if not url:
        raise RuntimeError(f"{name} {version}: no https repository in its manifest ({entry.get('repository')!r})")
    commit, why = find_commit(url, entry)
    if not commit:
        raise RuntimeError(f"{name} {version}: {url}: {why}")
    path = (entry.get("path_in_vcs") or "").strip("/")
    with tempfile.TemporaryDirectory() as tmp:
        git(["init", "-q", tmp])
        git(["fetch", "-q", "--depth", "1", "--filter=blob:none", url, commit], cwd=tmp)
        listing = git(["ls-tree", "-r", "--name-only", "FETCH_HEAD"], cwd=tmp).stdout.splitlines()
        dirs = [""]
        parts = [p for p in path.split("/") if p]
        for i in range(len(parts)):
            dirs.append("/".join(parts[: i + 1]))
        picked = []
        for f in listing:
            parent = f.rsplit("/", 1)[0] if "/" in f else ""
            if parent in dirs and notices.is_licence_file(pathlib.PurePosixPath(f)):
                picked.append(f)
        blobs = {f: git(["show", f"FETCH_HEAD:{f}"], cwd=tmp).stdout for f in sorted(picked)}
    d.mkdir(parents=True, exist_ok=True)
    lines = [
        "# Upstream licence files for a crate whose package ships none",
        "# (scripts/notices/clarify.py).",
        f"crate = {json.dumps(name)}",
        f"version = {json.dumps(version)}",
        f"repository = {json.dumps(url)}",
        f"commit = {json.dumps(commit)}",
        f"commit_from = {json.dumps(why)}",
        f"path_in_vcs = {json.dumps(path)}",
        f"looked_in = {json.dumps(['/' + x if x else '/' for x in dirs])}",
    ]
    has_notice = any(pathlib.PurePosixPath(f).name.upper().startswith("NOTICE") for f in blobs)
    if not blobs:
        lines.append(f"note = {json.dumps('no licence, copyright or NOTICE file upstream at ' + commit[:12] + ' (checked)')}")
    elif not has_notice:
        lines.append(f"note = {json.dumps('no NOTICE file upstream at ' + commit[:12] + ' (checked)')}")
    for f, body in blobs.items():
        stored = f.replace("/", "__")
        (d / stored).write_text(body)
        lines += ["", "[[file]]", f"upstream_path = {json.dumps(f)}", f"stored = {json.dumps(stored)}",
                  f"sha256 = {json.dumps(hashlib.sha256(body.encode()).hexdigest())}"]
    (d / "SOURCE.toml").write_text("\n".join(lines) + "\n")
    return f"{name} {version}: {len(blobs)} file(s) from {url} at {commit[:12]} ({why})"


def main(argv):
    if len(argv) != 2:
        sys.exit(__doc__.strip().split("\n\n")[1])
    plan = json.loads(pathlib.Path(argv[0]).read_text())
    out_root = pathlib.Path(argv[1])
    out_root.mkdir(parents=True, exist_ok=True)
    failed = 0
    for entry in plan:
        try:
            print(f"clarify: {fetch(entry, out_root)}")
        except (RuntimeError, subprocess.TimeoutExpired) as e:
            print(f"clarify: FAILED {e}", file=sys.stderr)
            failed += 1
    print(f"clarify: {len(plan) - failed} of {len(plan)} crates done")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main(sys.argv[1:])
