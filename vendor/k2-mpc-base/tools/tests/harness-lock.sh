# The kit's lock for a harness that is a cargo workspace of its own and keeps no lock of its own
# (tools/perf): sourced by a commands file for tools/job.sh (tools/tests/full.sh,
# tools/tests/every-test.sh), never run alone. POSIX sh.
#   harness_lock DIR NAME VERSION
# copies the kit's Cargo.lock to DIR/Cargo.lock and resolves it once, offline (cargo adds the
# harness's own package and drops what the harness doesn't use), then holds the result to the
# kit's: every package and version in it is the kit's lock's, but the harness's own (NAME
# VERSION). Anything else is red, each new package named. The steps after it then run --locked
# against that lock, on main and in a public cut alike. The one cargo call here that may change
# a lock is that resolve: in a public cut's gate, whose cargo adds --locked to every step
# (tools/tests/public-cut-gate.sh), it is the real cargo (MPC_CARGO_REAL), and what it made is
# checked here before anything uses it. The caller removes DIR/Cargo.lock when it is done.
harness_lock_pairs() { awk '/^name = /{n=$3} /^version = /{if (n != "") print n, $3}' "$1" | sort -u; }
harness_lock() {
  hl_d=$1; hl_own="\"$2\" \"$3\""; hl_t=$(mktemp -d)
  cp Cargo.lock "$hl_d/Cargo.lock" || { rm -rf "$hl_t"; return 1; }
  "${MPC_CARGO_REAL:-cargo}" metadata --offline --manifest-path "$hl_d/Cargo.toml" --format-version 1 > /dev/null 2> "$hl_t/err" \
    || { tail -20 "$hl_t/err"; echo "harness lock: $hl_d's lock does not resolve from the kit's"; rm -rf "$hl_t"; return 1; }
  harness_lock_pairs Cargo.lock > "$hl_t/kit"
  harness_lock_pairs "$hl_d/Cargo.lock" | comm -13 "$hl_t/kit" - > "$hl_t/new"
  if [ "$(cat "$hl_t/new")" != "$hl_own" ]; then
    sed 's/^/  [lock] new: /' "$hl_t/new" | head -20
    echo "harness lock: $hl_d's lock holds a package or version the kit's doesn't (beyond its own, $hl_own)"
    rm -rf "$hl_t"; return 1
  fi
  echo "=== $hl_d lock: $(harness_lock_pairs "$hl_d/Cargo.lock" | wc -l | tr -d ' ') packages, every one the kit's lock's at its version but the harness's own"
  rm -rf "$hl_t"
}
