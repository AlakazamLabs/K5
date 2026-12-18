#!/usr/bin/env bash
# provision-k2-server.sh's --with-db step (7b), hermetic: the script's own
# section, its paths moved into a temp folder, with stand-ins for apt,
# systemctl and the root helper. The helper stand-in refuses what the real
# one refuses this script: a bare `version` ("refused arguments", exit 2;
# the question is `helper version`), and `pg add-major` / `pg
# ensure-cluster` ("caller_not_daemon", exit 77: only the running daemon may
# ask; crates/k2-root-proto/src/verbs.rs, class()).
#
# - a new server gets the distribution's PostgreSQL, the log names its
#   version (and says so when K2 can't make databases on it), the step ends
#   with the RAM fence and never asks the helper something it refuses;
# - a server that has a cluster is adopted: no apt, no fence.
#
# Run with: bash tests/packaging/provision-with-db.sh
# Bites: PROVISION_SCRIPT names another copy of the script.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
SCRIPT="${PROVISION_SCRIPT:-$ROOT/scripts/provision-k2-server.sh}"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/provision-with-db.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
pass=0; fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; printf '%s\n' "${OUT:-}" | sed 's/^/      | /' >&2; fail=$((fail + 1)); }

BIN="$WORK/bin"; mkdir -p "$BIN"
stub() { { echo '#!/bin/bash'; cat; } >"$BIN/$1"; chmod +x "$BIN/$1"; }
stub systemctl <<'S'
exit 0
S
stub apt-cache <<'S'
printf 'postgresql:\n  Installed: (none)\n  Candidate: %s+257build1.1\n  Version table:\n' "$DISTRO_PG"
S
stub apt-get <<'S'
echo "apt-get $*" >>"$R/calls"
mkdir -p "$R/etc/postgresql/$DISTRO_PG/main"
echo "#listen_addresses = 'localhost'" >"$R/etc/postgresql/$DISTRO_PG/main/postgresql.conf"
S
cat >"$WORK/helper" <<'S'
#!/bin/bash
echo "helper $*" >>"$R/calls"
case "$*" in
	"helper version") echo '{"protocol": 26, "namespaces": {"pg": true, "pgmajor": true}}' ;;
	"pg add-major "*|"pg ensure-cluster "*) echo caller_not_daemon >&2; exit 77 ;;
	"pg install-ram-fence") echo '{"ok": true}' ;;
	*) echo "refused arguments" >&2; exit 2 ;;
esac
S
chmod +x "$WORK/helper"

# The section as it stands in the script, its paths under $R.
sed -n '/^# ── 7b\./,/^if \[ "\$BAKE_ONLY" = 1 \]; then$/p' "$SCRIPT" | sed '$d' \
	| sed -e 's#/etc/postgresql/\*#"$R"/etc/postgresql/*#g' -e 's#\${_conf\#/etc/postgresql/}#${_conf\#"$R"/etc/postgresql/}#g' \
		-e 's#-d /etc/postgresql #-d "$R/etc/postgresql" #' -e 's#/usr/local/libexec#"$R"/usr/local/libexec#g' >"$WORK/step.sh"
grep -q 'install-ram-fence' "$WORK/step.sh" || { echo "FAIL: step 7b isn't where this test looks" >&2; exit 1; }

box() { R="$WORK/$1"; export R; mkdir -p "$R/usr/local/libexec" "$R/etc"; cp "$WORK/helper" "$R/usr/local/libexec/k2-root-helper"; : >"$R/calls"; }
step() { # <the distribution's major> [VAR=value...]
	local m="$1"; shift
	OUT="$(env DISTRO_PG="$m" WITH_DB=1 ROOT_HELPER_MODE=root PATH="$BIN:$PATH" ${@+"$@"} bash -c '
		set -euo pipefail
		log() { echo "$*"; }; die() { echo "DIE: $*"; exit 1; }
		. "$1"' _ "$WORK/step.sh" 2>&1)" && RC=0 || RC=$?
}
said() { printf '%s\n' "$OUT" | grep -qF -- "$1"; }

echo "== a new server =="
box new; step 16
[ "$RC" = 0 ] && ok "--with-db goes through" || bad "--with-db (exit $RC)"
grep -q '^apt-get install .*postgresql postgresql-client$' "$R/calls" && ok "the distribution's PostgreSQL is installed" || bad "no apt-get install: $(tr '\n' ';' <"$R/calls")"
said "this distribution's PostgreSQL 16" && ok "the log names its version" || bad "the version isn't named"
! said "16 and 17 only" && ok "and says nothing more on 16" || bad "a warning on 16"
[ "$(grep '^helper' "$R/calls")" = "helper pg install-ram-fence" ] && ok "the helper is asked for the RAM fence alone, nothing it refuses" || bad "asked: $(grep '^helper' "$R/calls" | tr '\n' ';')"
box old; step 15
[ "$RC" = 0 ] && said "this distribution's PostgreSQL 15" && said "K2 makes databases on PostgreSQL 16 and 17 only" && ok "PostgreSQL 15: named, with what K2 can use" || bad "15 (exit $RC)"

echo "== a server that has a cluster =="
box has; mkdir -p "$R/etc/postgresql/17/main"; echo "port = 5432" >"$R/etc/postgresql/17/main/postgresql.conf"; step 16
[ "$RC" = 0 ] && said "adopted, not re-initialized and not reconfigured: 17/main" && [ ! -s "$R/calls" ] && ok "adopted, nothing installed or changed" || bad "adopt (exit $RC): $(tr '\n' ';' <"$R/calls")"

echo
echo "provision-with-db: $pass passed, $fail failed"
[ "$fail" = 0 ]
