# The landing gate's steps that are no part of tools/tests/full.sh and have no commands file of
# their own. A commands file for tools/job.sh (a --repo job: it needs git, cargo-nextest, clippy and rustfmt):
#   mpc_tools_doc    the tools binary's rustdoc, -D warnings
#   check_sh         scripts/check.sh, whole
#   cargo_deny, yanked, yanked_selftest   no yanked crate in any tracked lock, and the check's plant
#   paste_rows       the memory ceilings of a large paste and a large outside save, and their plant
#   tools_in_the_cut the tools binary's tests in the tree tools/public-cut.sh leaves (--no-commit,
#                    in a shared clone)
timed mpc_tools_doc env RUSTDOCFLAGS="-D warnings" cargo doc --locked --no-deps --manifest-path tools/mpc-tools/Cargo.toml
timed check_sh sh scripts/check.sh
CD=${K2_JOB_CACHE:-$HOME/.cargo}/cargo-deny; PATH="$CD/bin:$PATH"; export PATH
timed cargo_deny sh -c 'cargo deny --version > /dev/null 2>&1 || cargo install -q --locked --root "$1" cargo-deny' sh "$CD"
timed yanked sh tools/check-yanked.sh
timed yanked_selftest sh tools/test-check-yanked.sh
timed paste_rows sh tools/tests/paste-rows.sh
H=$(git -c safe.directory='*' rev-parse HEAD)
G=$(git -c safe.directory='*' rev-parse --path-format=absolute --git-common-dir)
D=$(mktemp -d)
timed cut_clone sh -c "export HOME='$D'; git config --global --add safe.directory '*' && git config --global user.name cut \
  && git config --global user.email cut@example.invalid && git clone -q --shared --no-checkout '$G' '$D/c' \
  && git -C '$D/c' checkout -q --detach $H"
timed cut_made sh -c "export HOME='$D'; cd '$D/c' && sh tools/public-cut.sh --no-commit > '$D/cut.log' 2>&1 || { tail -20 '$D/cut.log'; exit 1; }"
timed tools_in_the_cut ran cargo test --manifest-path "$D/c/tools/mpc-tools/Cargo.toml" -- --show-output
rm -rf "$D"
