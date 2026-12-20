#!/bin/sh
# Repo checks: formatting, lints (the mutants feature too), tests (unit, fixtures, refusals,
# merge rows, doc), the mutants, the licence gate at the locks' exact versions, the licence
# files, and no internal hostnames. Run on a build node. The xlsxwriter corpus test is NOT RUN here
# (scripts/public-corpus.sh fetches the files and runs it). The fuzz crate's
# targets are checked (cargo check --bins); only a release's public cut (scripts/release-cut.sh,
# which writes PUBLIC-CUT) leaves the fuzz crate out.
set -eu
cd "$(dirname "$0")/.."
# The fuzz crate is missing only from a public cut, which the PUBLIC-CUT marker names: missing
# without the marker fails (at its first line below), and the marker beside the fuzz crate fails
# here (a cut's marker on a tree that isn't a cut).
FUZZ=1
if [ -f PUBLIC-CUT ]; then
  if [ -f fuzz/Cargo.toml ]; then
    echo "check: PUBLIC-CUT and fuzz/Cargo.toml are both here: the marker belongs to a release cut only" >&2
    exit 1
  fi
  echo "SKIPPED: fuzz/Cargo.toml: a release cut leaves the fuzz crate out"
  FUZZ=0
fi
# every test target, feature and #[ignore] accounted for, and the scan's self-test (text only;
# CHECK_TARGETS_LANDING=1, the mode for landing a change, refuses pending rows)
sh scripts/check-targets.sh
sh scripts/test-check-targets.sh
cargo fmt -p k2-mpc-opc -- --check
[ "$FUZZ" = 0 ] || cargo fmt --manifest-path fuzz/Cargo.toml -- --check
cargo clippy -q --locked -p k2-mpc-opc --all-targets -- -D warnings
cargo clippy -q --locked -p k2-mpc-opc --features mutants --all-targets -- -D warnings
# the fuzz targets compile (cargo fuzz builds and runs them); a missing fuzz crate fails here
[ "$FUZZ" = 0 ] || cargo check -q --locked --manifest-path fuzz/Cargo.toml --bins
cargo test -q --locked -p k2-mpc-opc --all-targets
cargo test -q --locked -p k2-mpc-opc --doc
cargo test -q --locked -p k2-mpc-opc --features mutants --test mutants
# what a plain run leaves out, each test by name and counted apart
sh scripts/not-run.sh --ran mutants
sh scripts/check-licences.sh
sh scripts/oss-check.sh
sh scripts/check-private.sh
# no yanked crate in any tracked lock (cargo-deny's yanked rule; needs cargo-deny), and its self-test's plant
sh scripts/check-yanked.sh
sh scripts/test-check-yanked.sh
sh scripts/check-labels.sh
echo "repo checks: ok"
