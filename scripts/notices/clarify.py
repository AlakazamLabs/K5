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
import tomllib
import urllib.request
import zipfile
import io
import base64
import tarfile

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
    d = out_root / (entry.get("dir") or f"{name}@{version}")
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


def extra_files(entry):
    """(stored-name prefix, [(upstream path, text)], source) for one
    clarify-extra.toml entry."""
    if entry["kind"] == "submodule":
        with tempfile.TemporaryDirectory() as tmp:
            git(["init", "-q", tmp])
            git(["fetch", "-q", "--depth", "1", "--filter=blob:none", entry["repository"], entry["commit"]], cwd=tmp)
            sub = entry["submodule"]
            line = git(["ls-tree", "FETCH_HEAD", sub], cwd=tmp).stdout.split()
            if len(line) < 3 or line[1] != "commit":
                raise RuntimeError(f"{entry['crate']}: {sub} is not a submodule at {entry['commit'][:12]}")
            sub_commit = line[2]
            gm = git(["show", "FETCH_HEAD:.gitmodules"], cwd=tmp).stdout
            m = re.search(r'path = ' + re.escape(sub) + r'\s*\n\s*url = (\S+)', gm)
            if not m:
                raise RuntimeError(f"{entry['crate']}: no url for {sub} in .gitmodules")
            url = m.group(1)
            if url.startswith("http://"):
                url = "https://" + url[len("http://"):]
        with tempfile.TemporaryDirectory() as tmp:
            git(["init", "-q", tmp])
            git(["fetch", "-q", "--depth", "1", "--filter=blob:none", url, sub_commit], cwd=tmp)
            listing = git(["ls-tree", "-r", "--name-only", "FETCH_HEAD"], cwd=tmp).stdout.splitlines()
            names = entry.get("files") or [f for f in listing if notices.is_licence_file(pathlib.PurePosixPath(f))]
            out = [(f, git(["show", f"FETCH_HEAD:{f}"], cwd=tmp).stdout) for f in sorted(names)]
        return f"{sub}__", out, {"repository": url, "commit": sub_commit,
                                 "commit_from": f"the {sub} submodule of {entry['repository']} at {entry['commit']}"}
    if entry["kind"] == "nuget":
        pkg, ver = entry["package"], entry["package_version"]
        url = f"https://api.nuget.org/v3-flatcontainer/{pkg.lower()}/{ver}/{pkg.lower()}.{ver}.nupkg"
        with urllib.request.urlopen(url, timeout=120) as r:
            blob = r.read()
        z = zipfile.ZipFile(io.BytesIO(blob))
        out = []
        for f in entry["files"]:
            try:
                out.append((f, z.read(f).decode("utf-8")))
            except KeyError:
                raise RuntimeError(f"{entry['crate']}: {pkg} {ver} has no {f}")
        return "nuget__", out, {"repository": f"nuget:{pkg}", "commit": ver,
                                "commit_from": f"the {pkg} NuGet package {ver} (sha256 {hashlib.sha256(blob).hexdigest()})"}
    if entry["kind"] == "git":
        url, ref = entry["repository"], entry["ref"]
        commit = ref
        if not re.fullmatch(r"[0-9a-f]{40}", ref):
            r = git(["ls-remote", url, f"refs/tags/{ref}^{{}}", f"refs/tags/{ref}"], check=False)
            lines = [l.split("\t") for l in r.stdout.splitlines() if "\t" in l]
            peeled = [sha for sha, name in lines if name.endswith("^{}")]
            commit = (peeled or [sha for sha, _n in lines] or [None])[0]
            if not commit:
                raise RuntimeError(f"{entry['crate']}: {url} has no tag {ref}")
        path = (entry.get("path") or "").strip("/")
        with tempfile.TemporaryDirectory() as tmp:
            git(["init", "-q", tmp])
            git(["fetch", "-q", "--depth", "1", "--filter=blob:none", url, commit], cwd=tmp)
            listing = git(["ls-tree", "-r", "--name-only", "FETCH_HEAD"], cwd=tmp).stdout.splitlines()
            dirs = [""] + ["/".join(path.split("/")[: i + 1]) for i in range(len(path.split("/")))] if path else [""]
            names = entry.get("files") or [f for f in listing if (f.rsplit("/", 1)[0] if "/" in f else "") in dirs
                                            and notices.is_licence_file(pathlib.PurePosixPath(f))]
            out = [(f, git(["show", f"FETCH_HEAD:{f}"], cwd=tmp).stdout) for f in sorted(names)]
        return "", out, {"repository": url, "commit": commit, "commit_from": f"{entry.get('why', 'the ref ' + ref)}"}
    if entry["kind"] == "npm":
        name, ver = entry["crate"], entry["version"]
        with urllib.request.urlopen(f"https://registry.npmjs.org/{name}/{ver}", timeout=120) as r:
            meta = json.load(r)
        dist = meta["dist"]
        with urllib.request.urlopen(dist["tarball"], timeout=120) as r:
            blob = r.read()
        algo, _, want = dist["integrity"].partition("-")
        if algo != "sha512" or base64.b64encode(hashlib.sha512(blob).digest()).decode() != want:
            raise RuntimeError(f"{name} {ver}: the tarball does not match the registry's integrity {dist['integrity'][:20]}...")
        tf = tarfile.open(fileobj=io.BytesIO(blob), mode="r:gz")
        out = []
        for f in entry["files"]:
            m = tf.extractfile(f)
            if m is None:
                raise RuntimeError(f"{name} {ver}: the tarball has no {f}")
            out.append((f, m.read().decode("utf-8")))
        return "", out, {"repository": f"npm:{name}", "commit": ver,
                         "commit_from": f"the npm package {name}@{ver} ({dist['integrity'][:24]}...)"}
    raise RuntimeError(f"{entry['crate']}: unknown kind {entry['kind']!r}")


def fetch_extra(entry, out_root):
    name, version = entry["crate"], entry["version"]
    d = out_root / (entry.get("dir") or f"{name}@{version}")
    src = d / "SOURCE.toml"
    if not src.is_file():
        if entry["kind"] not in ("npm", "git"):
            raise RuntimeError(f"{name} {version}: no SOURCE.toml yet (its own upstream comes first)")
        d.mkdir(parents=True, exist_ok=True)
        src.write_text(f"# Data for the notices (scripts/notices/clarify-extra.toml).\ncrate = {json.dumps(name)}\n"
                       f"version = {json.dumps(version)}\nrepository = {json.dumps(entry.get('repository', 'npm:' + name))}\n"
                       f"commit = {json.dumps(entry.get('ref', version))}\n")
    if f"# extra: {entry['kind']}" in src.read_text():
        return f"{name} {version}: extra {entry['kind']} kept (already checked in)"
    prefix, files, source = extra_files(entry)
    lines = [f"", f"# extra: {entry['kind']} ({source['commit_from']})"]
    for f, body in files:
        stored = prefix + f.replace("/", "__")
        (d / stored).write_text(body)
        lines += ["", "[[file]]", f"upstream_path = {json.dumps(f)}", f"stored = {json.dumps(stored)}",
                  f"sha256 = {json.dumps(hashlib.sha256(body.encode()).hexdigest())}",
                  f"repository = {json.dumps(source['repository'])}", f"commit = {json.dumps(source['commit'])}"]
    with open(src, "a") as fh:
        fh.write("\n".join(lines) + "\n")
    return f"{name} {version}: extra {entry['kind']}: {len(files)} file(s) from {source['repository']} at {source['commit']}"


def main(argv):
    if len(argv) != 2:
        sys.exit(__doc__.strip().split("\n\n")[1])
    plan = json.loads(pathlib.Path(argv[0]).read_text())
    out_root = pathlib.Path(argv[1])
    out_root.mkdir(parents=True, exist_ok=True)
    failed = 0
    extra_toml = pathlib.Path(__file__).resolve().parent / "clarify-extra.toml"
    extras = tomllib.loads(extra_toml.read_text()).get("extra", []) if extra_toml.is_file() else []
    # A package clarify-extra.toml names by its own ref is fetched there.
    by_extra = {e.get("dir") for e in extras if e["kind"] in ("git", "npm")}
    plan = [e for e in plan if e.get("dir") not in by_extra]
    for entry in plan:
        try:
            print(f"clarify: {fetch(entry, out_root)}")
        except (RuntimeError, subprocess.TimeoutExpired) as e:
            print(f"clarify: FAILED {e}", file=sys.stderr)
            failed += 1
    for entry in extras:
        try:
            print(f"clarify: {fetch_extra(entry, out_root)}")
        except (RuntimeError, subprocess.TimeoutExpired, OSError) as e:
            print(f"clarify: FAILED extra {e}", file=sys.stderr)
            failed += 1
    print(f"clarify: {len(plan) - failed} of {len(plan)} crates done, {len(extras)} extra")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main(sys.argv[1:])
