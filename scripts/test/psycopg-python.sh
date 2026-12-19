#!/usr/bin/env bash
# Print a Python that has psycopg, for a drill that dials Postgres as an
# App's driver does: this machine's python3 with psycopg's wheels beside it.
# No venv and no pip, which many nodes don't have. The versions and their
# SHA-256 are pinned here (PyPI's). Linux x86_64, Python 3.10 to 3.15. Test
# rigs only: never shipped.
#
#   REALPG_PY="$(bash scripts/test/psycopg-python.sh <folder>)"
set -euo pipefail
dir="${1:?usage: psycopg-python.sh <folder>}"
mkdir -p "$dir"
dir="$(cd "$dir" && pwd)"
if ! [ -x "$dir/python" ] || ! "$dir/python" -c 'import psycopg' 2>/dev/null; then
    rm -rf "$dir/lib"
    python3 -I - "$dir/lib" <<'PY'
import hashlib, io, json, sys, urllib.request, zipfile
tag = "cp%d%d" % sys.version_info[:2]
wheels = [
    ("psycopg", "3.3.10", "psycopg-3.3.10-py3-none-any.whl", "a0c6910e905c0bf28ece8a5c6374ecacdb21c32938dc376090add4b59b433440"),
    ("typing-extensions", "4.16.0", "typing_extensions-4.16.0-py3-none-any.whl", "481caa481374e813c1b176ada14e97f1f67a4539ce9cfeb3f350d78d6370c2e8"),
]
binary = {
    "cp310": "42e925f10a46c39f0147f224253c98b3fbbdb8fb68238ce512a65a43ec058e17",
    "cp311": "5fdac5a2f25f9d9909a3056ef0e9c8fe42b6d56f718845cda225de2c1a9c4121",
    "cp312": "65e34b4ed6435022128c8a070ef8ae3476590ba7be4b6a4c418189791a90a8f8",
    "cp313": "af0800674809826be11e4889307d910e8a668debbcf0fbbb5e27d815e2ad1595",
    "cp314": "0ab32f513244d792440112e7b3b43e75de9acfb04cd2c2b6e590aaafe6530e92",
    "cp315": "7684a1b0fad57299fa7f3d54155b77afb4198601558b9fa7e870ef04d009980b",
}
if tag not in binary:
    sys.exit("psycopg-python: no pinned wheel for Python %d.%d" % sys.version_info[:2])
wheels.append(("psycopg-binary", "3.3.10", "psycopg_binary-3.3.10-%s-%s-manylinux2014_x86_64.manylinux_2_17_x86_64.whl" % (tag, tag), binary[tag]))
for project, version, name, sha in wheels:
    with urllib.request.urlopen("https://pypi.org/pypi/%s/%s/json" % (project, version), timeout=60) as r:
        url = [u["url"] for u in json.load(r)["urls"] if u["filename"] == name]
    if not url:
        sys.exit("psycopg-python: PyPI has no %s" % name)
    with urllib.request.urlopen(url[0], timeout=120) as r:
        raw = r.read()
    if hashlib.sha256(raw).hexdigest() != sha:
        sys.exit("psycopg-python: %s isn't the pinned file" % name)
    zipfile.ZipFile(io.BytesIO(raw)).extractall(sys.argv[1])
PY
    printf '#!/bin/sh\nPYTHONPATH="%s" exec python3 "$@"\n' "$dir/lib" >"$dir/python"
    chmod +x "$dir/python"
fi
"$dir/python" -c 'import psycopg'
echo "$dir/python"
