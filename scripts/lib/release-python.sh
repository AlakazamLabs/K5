# shellcheck shell=bash
# release-python.sh: a python3 with tomllib (Python 3.11 or later) for
# release.sh and the tests that run its scripts. macOS's own python3 is 3.9:
# without this a release ended at Step 1.7 (the third-party notices), after
# minutes of building its tools.
#
#   k2_release_python [<folder with a python3> ...]
#
# python3 on PATH has it: nothing happens. Else the first python3 in the
# folders that has it is taken for this run alone, and that is said (the
# folders by default: Homebrew's, python.org's and mise's, newest first):
# a new temp folder with one link, python3, goes first on PATH, never the
# whole folder, where anything may be installed beside it.
# k2_release_python_done removes it (every EXIT trap of release.sh calls it).
# None has it: one line with the version found and where to get one, exit 1.
# Works in bash 3.2 under set -u, where "$@" with nothing in it is an error.
k2_release_python() {
    python3 -I -c 'import tomllib' >/dev/null 2>&1 && return 0
    local have d v at
    have="$(python3 --version 2>&1)" || have="no python3"
    if [ $# = 0 ]; then
        for v in 14 13 12 11; do
            set -- ${1+"$@"} "/opt/homebrew/opt/python@3.$v/libexec/bin" "/usr/local/opt/python@3.$v/libexec/bin" \
                "/Library/Frameworks/Python.framework/Versions/3.$v/bin" "${HOME:-/nonexistent}/.local/share/mise/installs/python/3.$v/bin"
        done
    fi
    for d in ${1+"$@"}; do
        if [ -x "$d/python3" ] && "$d/python3" -I -c 'import tomllib' >/dev/null 2>&1; then
            at="$(mktemp -d "${TMPDIR:-/tmp}/k2-release-python.XXXXXX")" && ln -s "$d/python3" "$at/python3" \
                || { echo "FATAL: can't make a folder for this run's python3" >&2; return 1; }
            export K2_RELEASE_PYTHON_AT="$at" PATH="$at:$PATH"
            echo "python3 for this run: $d/python3 ($("$d/python3" --version 2>&1)); the one on PATH is $have, too old for the release" >&2
            return 0
        fi
    done
    echo "FATAL: the release needs Python 3.11 or later as python3 (its scripts read TOML); this one is $have. Get one with: brew install python@3.12" >&2
    return 1
}

# Removes this run's link and its folder, nothing else. A rehearsal's inner
# release.sh is the same process with the same folder: whoever ends removes it.
k2_release_python_done() {
    local at="${K2_RELEASE_PYTHON_AT:-}"
    [ -n "$at" ] && [ -L "$at/python3" ] || return 0
    rm -f "$at/python3" && rmdir "$at" || true
    unset K2_RELEASE_PYTHON_AT
}
