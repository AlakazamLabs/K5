# The packs a host vendors, each beside this checkout of the kit, as a commands file for
# tools/job.sh: the part `packs` of tools/gate-parts.txt. A release runs it at its public cut.
#   PACKS="markdown text" sh tools/job.sh tools/tests/packs.sh
# Each pack is a checkout beside the kit's (../k2-mpc-NAME, at the commit the host vendors), with
# any pack it depends on beside it. Three steps a pack:
#   lock_moved_NAME   its lock takes this kit's version; the lines that move are printed
#   tests_NAME        its whole suite, --locked, on that lock
#   put_back_NAME     its checkout is its commit's again
# PACKS: the packs, required: the list is the host's, so none is assumed here.
settings PACKS
: "${PACKS:?PACKS: the packs to run}"
PK_D=$(mktemp -d); PK_ROOT=$PWD
pack_lock() { # NAME: prints what moves, for the host to take with it
  cp Cargo.lock "$PK_D/$1.lock" && cargo update -q -p k2-mpc-base || return 1
  diff "$PK_D/$1.lock" Cargo.lock > "$PK_D/d"; [ $? -le 1 ] || return 1
  echo "pack $1 at $(git -c safe.directory='*' rev-parse HEAD): lock lines changed: $(grep '^[<>]' "$PK_D/d" | tr '\n' ' ')"
  cargo metadata -q --format-version 1 --locked > /dev/null
}
for pk in $PACKS; do
  if ! cd "$PK_ROOT/../k2-mpc-$pk" 2>/dev/null; then timed "lock_moved_$pk" sh -c 'echo "packs: no checkout ../k2-mpc-$1"; exit 1' sh "$pk"; continue; fi
  timed "lock_moved_$pk" pack_lock "$pk"
  timed "tests_$pk" ran cargo test --locked --workspace --no-fail-fast
  timed "put_back_$pk" sh -c 'cp "$1" Cargo.lock && s=$(git -c safe.directory="*" status --porcelain) && { [ -z "$s" ] || { printf "%s\n" "$s" | head; exit 1; }; }' sh "$PK_D/$pk.lock"
  cd "$PK_ROOT"
done
rm -rf "$PK_D"
