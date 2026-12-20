#!/bin/sh
# The client's cross-version rows (client/WIRE.md, Wire versions; client/test/xver.test.ts): this
# kit's JS client against a reference live host (tools/xver/host) built on an older kit's real
# session, from that kit's tag: v0.20.0 (wire 3) end to end, v0.14.0 (wire 2) refused cleanly
# when the client asks for wire 3, and this tree's own kit as the control.
#
#   tools/xver/xver.sh layout <dir>   no cargo: <dir>/v0.20.0.tar.gz and <dir>/v0.14.0.tar.gz,
#                                     each tag's `git archive` (the tags' commits are release
#                                     cuts, not in main's history, so they travel as archives)
#   tools/xver/xver.sh node <dir>     on a node with Rust and Node (`--needs rust@stable,node@22`),
#                                     from the repo root: lays each kit out beside a copy of the
#                                     host (<dir>/<name>/kit, <dir>/<name>/host; `main` is this
#                                     tree's HEAD), builds the three hosts (`wire2` for v0.14.0),
#                                     then runs the rows with XVER_HOST_V020, XVER_HOST_V014 and
#                                     XVER_HOST_MAIN. XVER_PLANT, when set, is passed on (a plant
#                                     run: the named rows must fail). It prints `XVER OK`.
#
#   tools/xver/xver.sh stop-layout <dir>   no cargo: the older clients an app may still carry, each
#                                     tag's client/src: 0.11.0 (v0.10.0.2) and 0.27.0 (v0.28.1)
#   tools/xver/xver.sh stop <dir>     on a node with Rust and Node: tabs through abrupt stops of a
#                                     server on this tree's kit (client/test/stop.test.ts), with
#                                     those clients and this one, on both engines; then the plant
#                                     `lost-not-filled`, which must turn every row red. It prints
#                                     `STOP OK`.
#
# With a compute runner that ships the checkout, lay out inside it (an untracked dir) and send
# it with the job:
#   tools/xver/xver.sh layout xver-run
#   k2 compute run --repo <repo> --dirty --needs rust@stable,node@22 --cpus 4 --mem 8G \
#     -- sh tools/xver/xver.sh node xver-run
set -eu
MODE=${1:?layout <dir> | node <dir>}
OUT=${2:?dir}
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
case $MODE in
  layout)
    rm -rf "$OUT"; mkdir -p "$OUT"
    for tag in v0.20.0 v0.14.0; do
      git -C "$ROOT" archive --format=tar.gz "$tag" > "$OUT/$tag.tar.gz"
    done
    echo "laid out: $OUT (v0.20.0, v0.14.0)"
    ;;
  node)
    OUT=$(cd "$OUT" && pwd)
    # lay_out NAME: <dir>/NAME/kit (its kit, the workspace cut to crates/base) and
    # <dir>/NAME/host (this tree's host, with that kit's lock to resolve from)
    lay_out() {
      rm -rf "$OUT/$1"; mkdir -p "$OUT/$1/kit" "$OUT/$1/host"
      if [ "$1" = main ]; then
        git -C "$ROOT" archive HEAD | tar -x -C "$OUT/$1/kit"
      else
        tar -xzf "$OUT/$1.tar.gz" -C "$OUT/$1/kit"
      fi
      sed -i.bak 's|^members = .*|members = ["crates/base"]|' "$OUT/$1/kit/Cargo.toml"
      rm "$OUT/$1/kit/Cargo.toml.bak"
      cp -R "$ROOT/tools/xver/host/." "$OUT/$1/host/"
      cp "$OUT/$1/kit/Cargo.lock" "$OUT/$1/host/Cargo.lock"
    }
    build() { # build NAME [FEATURES]: the host's binary path on stdout (a target dir per kit)
      t=${CARGO_TARGET_DIR:+$CARGO_TARGET_DIR/xver-$1}; t=${t:-$OUT/$1/host/target}
      (cd "$OUT/$1/host" && cargo build -q --release --target-dir "$t" ${2:+--features "$2"} >&2)
      [ -x "$t/release/xver-host" ] || { echo "xver.sh: no host binary for $1 at $t" >&2; exit 1; }
      echo "$t/release/xver-host"
    }
    for n in v0.20.0 v0.14.0 main; do lay_out "$n"; done
    echo "== hosts"
    XVER_HOST_V020=$(build v0.20.0)
    XVER_HOST_V014=$(build v0.14.0 wire2)
    XVER_HOST_MAIN=$(build main shares)
    for h in "$XVER_HOST_V020" "$XVER_HOST_V014" "$XVER_HOST_MAIN"; do
      echo "host $(echo '{"ctl":"quit"}' | "$h" | head -1): $h"
    done
    export XVER_HOST_V020 XVER_HOST_V014 XVER_HOST_MAIN
    echo "== the rows${XVER_PLANT:+ (plant: $XVER_PLANT)}"
    rc=0
    (cd "$ROOT/client" && npm ci --no-audit --no-fund >/dev/null && XVER=1 npx vitest run test/xver.test.ts) || rc=$?
    [ "$rc" = 0 ] || { echo "xver.sh: the rows failed (exit $rc)"; exit "$rc"; }
    echo "XVER OK"
    ;;
  stop-layout)
    rm -rf "$OUT"; mkdir -p "$OUT"
    for c in "0.11.0 v0.10.0.2" "0.27.0 v0.28.1"; do
      git -C "$ROOT" archive --format=tar.gz "${c#* }" client/src client/package.json > "$OUT/client-${c% *}.tar.gz"
    done
    echo "laid out: $OUT (clients 0.11.0, 0.27.0)"
    ;;
  stop)
    OUT=$(cd "$OUT" && pwd)
    rm -rf "$OUT/stop"; mkdir -p "$OUT/stop/kit" "$OUT/stop/host"
    git -C "$ROOT" archive HEAD | tar -x -C "$OUT/stop/kit"
    sed -i.bak 's|^members = .*|members = ["crates/base"]|' "$OUT/stop/kit/Cargo.toml"
    cp -R "$ROOT/tools/xver/host/." "$OUT/stop/host/"
    cp "$ROOT/Cargo.lock" "$OUT/stop/host/Cargo.lock"
    t=${CARGO_TARGET_DIR:+$CARGO_TARGET_DIR/xver-stop}; t=${t:-$OUT/stop/host/target}
    (cd "$OUT/stop/host" && cargo build -q --release --target-dir "$t" --features stop,k2-mpc-base/native)
    OLD="$ROOT/client/test/xver-old"
    rm -rf "$OLD"; trap 'rm -rf "$OLD"' EXIT
    for v in 0.11.0 0.27.0; do
      mkdir -p "$OLD/$v"
      tar -xzf "$OUT/client-$v.tar.gz" -C "$OLD/$v" --strip-components 1
      got=$(sed -n 's/^  "version": "\([^"]*\)".*/\1/p' "$OLD/$v/package.json")
      [ "$got" = "$v" ] || { echo "xver.sh: client $v is $got"; exit 1; }
    done
    export XVER=1 XVER_HOST_STOP="$t/release/xver-host" XVER_CLIENTS="0.11.0 0.27.0 now"
    (cd "$ROOT/client" && npm ci --no-audit --no-fund >/dev/null)
    # rows RUN_LOG: "<passed> <failed>", from the runner's own summary
    rows() {
      sed 's/\x1b\[[0-9;]*m//g' "$1" | awk '/^ *Tests /{p=f=0; for(i=2;i<=NF;i++){if($i~/^passed/)p=$(i-1); if($i~/^failed/)f=$(i-1)}} END{print p+0, f+0}'
    }
    # 3 clients, 2 engines, 7 rows each
    WANT=42; L=$(mktemp); rc=0
    (cd "$ROOT/client" && npx vitest run test/stop.test.ts --reporter verbose) > "$L" 2>&1 || rc=$?
    grep -E '✓|×|^ *Tests |AssertionError|^ *[-+] ' "$L" | cut -c1-220 | head -320
    [ "$rc $(rows "$L")" = "0 $WANT 0" ] || { echo "xver.sh: the rows failed (exit $rc, passed and failed: $(rows "$L"), want $WANT 0)"; exit 1; }
    echo "== the plant: the lost numbers left out of the answer"
    rc=0
    (cd "$ROOT/client" && XVER_PLANT=lost-not-filled npx vitest run test/stop.test.ts --reporter verbose) > "$L" 2>&1 || rc=$?
    grep -E '✓|^ *Tests ' "$L" | cut -c1-200
    [ "$rc $(rows "$L")" = "1 0 $WANT" ] || { echo "xver.sh: the plant was not caught by every row (exit $rc, passed and failed: $(rows "$L"))"; exit 1; }
    echo "STOP OK: $WANT rows, the plant caught by each"
    ;;
  *) echo "usage: xver.sh layout|stop-layout <dir> | node|stop <dir>" >&2; exit 2 ;;
esac
