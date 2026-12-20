# Every N-1 check (tools/n1/n1.sh) against one earlier release, as a commands file for
# tools/job.sh: the part n1:PREV of tools/gate-parts.txt.
#   N1_PREV=v0.28.1 sh tools/job.sh tools/tests/n1.sh
# The modes are read from n1.sh itself, so a new one is in the next run. Each is laid out in a
# folder of its own and is a step: red unless it ends with its OK line and no row of its was
# missing; a mode that says it doesn't apply to this release (exit 3) is printed as NOT RUN with
# its reason, and at least one must have checked something. Needs Rust, and Node for the wire.
#   N1_PREV      the earlier release's tag
# Its kit comes from .mpc-n1-prev.tgz at the root when there is one, else from the tag: a job's
# checkout may hold no tag (`git archive --format=tar.gz -o .mpc-n1-prev.tgz TAG`, sent with the
# job; part-line.sh counts no root file of that name as a change).
settings N1_PREV
: "${N1_PREV:?N1_PREV: the earlier release}"
N1_D=$(mktemp -d); N1_ROOT=$PWD; N1_OKS=0
n1_layout() { # NAME: the layout node-NAME runs on
  for n1_l in "layout$1" "layout${1%-prev}"; do
    if sed -n 's/^  \(layout[a-z|-]*\)).*/\1/p' tools/n1/n1.sh | tr '|' '\n' | grep -qxF -- "$n1_l"; then echo "$n1_l"; return 0; fi
  done
  [ "$1" = -wire ] && { echo layout-both; return 0; }
  echo "n1: no layout for node$1 in tools/n1/n1.sh" >&2; return 1
}
n1_mode() { # NAME: `` for node, `-both` for node-both...
  n1_l=$(n1_layout "$1") || return 1
  a=.mpc-n1-prev.tgz
  [ -f "$a" ] && a=$N1_ROOT/$a || a=
  rm -rf "$N1_D/x"
  env -u CARGO_TARGET_DIR -u RUSTC_WRAPPER N1_PREV_ARCHIVE="$a" sh tools/n1/n1.sh "$n1_l" "$N1_PREV" "$N1_D/x" > "$N1_D/log" 2>&1 \
    || { tail -40 "$N1_D/log"; echo "n1: $n1_l failed"; return 1; }
  r=0; env -u CARGO_TARGET_DIR -u RUSTC_WRAPPER N1_THIS_TARGET="$N1_D/this" sh tools/n1/n1.sh "node$1" "$N1_D/x" > "$N1_D/log" 2>&1 || r=$?
  rm -rf client/test/n1-prev "$N1_D/x"
  if [ "$r" = 3 ] && grep -q '^N-1 .* NOT-APPLICABLE: ' "$N1_D/log"; then
    echo "NOT RUN: node$1: $(sed -n 's/^N-1 .* NOT-APPLICABLE: //p' "$N1_D/log" | head -1)"; return 0
  fi
  [ "$r" = 0 ] || { tail -80 "$N1_D/log"; return "$r"; }
  grep -E '^(N-1 |test .* \.\.\. ok|test result: | +(Running|Tests|PASS) )' "$N1_D/log"
  grep -qE '^N-1 .*OK$' "$N1_D/log" || { echo "n1: node$1 ended with no OK line"; return 1; }
  if grep -qE '^test result: ok\. 0 passed' "$N1_D/log"; then echo "n1: node$1 asked for a row that isn't there"; return 1; fi
  N1_OKS=$((N1_OKS + 1))
}
for n1_m in $(sed -n 's/^  \(node[a-z-]*\)).*/\1/p' tools/n1/n1.sh); do timed "$n1_m" n1_mode "${n1_m#node}"; done
timed n1_checked sh -c 'echo "$1 modes checked something"; [ "$1" -gt 0 ]' sh "$N1_OKS"
rm -rf "$N1_D"
