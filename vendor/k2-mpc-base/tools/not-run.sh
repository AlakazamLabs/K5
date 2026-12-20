#!/bin/sh
# Name every test a plain `cargo test` leaves out, so a run never reads as more than it was, each
# as a `NOT RUN:` line with its reason, then their counts:
#   - an `#[ignore]`d test (a corpus, a kept file, a measurement: what a build doesn't have at
#     hand). Cargo counts these apart (`ignored`, cargo-nextest's `skipped`), but with no name;
#   - a test file behind a feature that is off by default (the planted bugs), or with
#     `test = false` in its manifest. Cargo says nothing of these at all.
# Text only: nothing is built or run.
#
#   tools/not-run.sh [--ran NAME]... [ROOT]
#
# --ran NAME: this run did run the ignored test NAME, or the test file NAME.rs, by name.
#
# It fails on a test that returns early when something it needs isn't there (`let Some(dir) = ...
# else { return; }`): cargo counts that one as passed. Make it an #[ignore]d test that fails
# without what it needs, with the script that runs it in its reason (tools/check-targets.sh
# checks that). POSIX sh, find and awk only.
# Exit 0, 1 for a test that returns early, 2 for a usage error.
set -eu
export LC_ALL=C
RAN=" "
while [ "${1:-}" = --ran ]; do
  RAN="$RAN${2:?usage: not-run.sh [--ran NAME]... [ROOT]} "
  shift 2
done
case $# in 0|1) ;; *) echo "usage: not-run.sh [--ran NAME]... [ROOT]" >&2; exit 2 ;; esac
cd "${1:-$(dirname "$0")/..}"
LIST=$(mktemp)
trap 'rm -f "$LIST"' EXIT
# the manifests first: what they switch off is known before the test files are read
find . -name Cargo.toml -not -path './vendor/*' -not -path '*/target/*' -not -path './.git/*' | sort > "$LIST"
find . -name '*.rs' -not -path './vendor/*' -not -path '*/target/*' -not -path './.git/*' | sort >> "$LIST"
grep -q '\.rs$' "$LIST" || { echo "not-run: no Rust file here" >&2; exit 2; }
awk -v ran="$RAN" '
  function quoted(s) { sub(/^[^"]*"/, "", s); sub(/".*$/, "", s); return s }
  function stem(f) { sub(/^.*\//, "", f); sub(/\.rs$/, "", f); return f }
  # a [[test]] block of the manifest in dir is over: what it says of its file
  function block_end(   f) {
    if (name != "") {
      f = dir (path != "" ? path : "tests/" name ".rs")
      if (off) why_off[f] = "test = false in its manifest: run by name"
      else if (need != "") why_off[f] = "needs --features " need
    }
    name = path = need = ""; off = 0
  }
  function manifest(m,   line, sect, dflt, f) {
    dir = m; sub(/[^\/]*$/, "", dir); sect = ""; dflt = " "; name = path = need = ""; off = 0
    while ((getline line < m) > 0) if (line ~ /^default[ \t]*=/) { gsub(/[^A-Za-z0-9_-]+/, " ", line); dflt = line " " }
    close(m)
    while ((getline line < m) > 0) {
      if (line ~ /^\[/) { block_end(); sect = line; continue }
      if (sect !~ /^\[\[test\]\]/) continue
      if (line ~ /^name[ \t]*=/) name = quoted(line)
      else if (line ~ /^path[ \t]*=/) path = quoted(line)
      else if (line ~ /^test[ \t]*=[ \t]*false/) off = 1
      else if (line ~ /^required-features[ \t]*=/) { f = quoted(line); if (index(dflt, " " f " ") == 0) need = f }
    }
    block_end(); close(m)
  }
  /Cargo\.toml$/ { manifest($0); next }
  {
    file = $0; show = file; sub(/^\.\//, "", show); gate = why_off[file]; n = 0; tests = 0
    why = ""; held = 0; at = 0; test = 0
    while ((getline line < file) > 0) {
      n++
      if (line ~ /^#!\[cfg\(feature = "/) gate = "needs --features " quoted(line)
      if (line ~ /^[ \t]*#\[test\]/) { test = 1; tests++ }
      else if (line ~ /^}/) { test = 0; at = 0 }
      if (gate != "") continue
      if (line ~ /^[ \t]*#\[ignore/) { why = line ~ /"/ ? quoted(line) : "no reason given"; held = 1 }
      else if (held && line ~ /^[ \t]*(pub[ \t]+)?(async[ \t]+)?fn[ \t]/) {
        t = line; sub(/^.*fn[ \t]+/, "", t); sub(/[^A-Za-z0-9_].*$/, "", t); held = 0
        if (index(ran, " " t " ")) run++
        else { print "NOT RUN: " show "::" t ": " why; left++ }
      }
      # in a #[test]: `let PATTERN = ... else {` and a bare `return;` before the block closes
      if (test && line ~ /^    let .* else \{$/) at = n
      else if (at && line ~ /^[ \t]*return;[ \t]*$/) {
        print "not-run: " show ":" at ": a test returns early here, and cargo counts it as passed: #[ignore] it"
        bad++; at = 0
      } else if (at && line ~ /^[ \t]*\};[ \t]*$/) at = 0
    }
    close(file)
    if (gate != "" && tests) {
      if (index(ran, " " stem(file) " ")) run++
      else { print "NOT RUN: " show " (" tests " test(s)): " gate; files++ }
    }
  }
  END {
    printf "not-run: %d ignored test(s) and %d test file(s) NOT RUN here", left, files
    if (run) printf ", %d run by name", run
    print (bad ? "; " bad " early return(s)" : "")
    exit (bad ? 1 : 0)
  }' "$LIST"
