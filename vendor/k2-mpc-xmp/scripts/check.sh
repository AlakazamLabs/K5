#!/bin/sh
# Repo checks: formatting, lints (the library as a host builds it, and every target), tests (the
# planted bugs too), licences, the licence files, no internal hostnames. Reading and writing are one
# build. The public corpus test is NOT RUN here (scripts/public-corpus.sh fetches the files and
# runs it).
set -eu
cd "$(dirname "$0")/.."
# every test target, feature and #[ignore] accounted for, and the scan's self-test (text only;
# CHECK_TARGETS_LANDING=1, the mode for landing a change, refuses pending rows)
sh scripts/check-targets.sh
sh scripts/test-check-targets.sh
# Our packages only: `--all` would also format the kit, a path dependency with its own style.
cargo fmt -p k2-mpc-xmp -- --check
cargo fmt --manifest-path fuzz/Cargo.toml -p k2-mpc-xmp-fuzz -- --check
cargo clippy -q --locked -p k2-mpc-xmp --lib -- -D warnings
cargo clippy -q --locked -p k2-mpc-xmp --all-targets -- -D warnings
cargo clippy -q --locked -p k2-mpc-xmp --all-targets --all-features -- -D warnings
cargo clippy -q --locked --manifest-path fuzz/Cargo.toml --all-targets -- -D warnings
cargo test -q --locked -p k2-mpc-xmp --all-targets
# the planted bugs, each caught by its row
cargo test -q --locked -p k2-mpc-xmp --features mutants --test mutants
# what a plain run leaves out, each test by name and counted apart
sh scripts/not-run.sh --ran mutants
sh scripts/check-licences.sh
sh scripts/oss-check.sh
sh scripts/check-private.sh
# no yanked crate in any tracked lock (cargo-deny's yanked rule; needs cargo-deny), and its self-test's plant
sh scripts/check-yanked.sh
sh scripts/test-check-yanked.sh
# no RustSec advisory in any tracked lock but the ones scripts/advisories-ignore.txt names
# (cargo-deny, every rule; needs cargo-deny and the advisory database), and its self-test's plants
sh scripts/check-advisories.sh
sh scripts/test-check-advisories.sh
echo "repo checks: ok"
