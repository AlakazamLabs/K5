#!/usr/bin/env bash
# k2 clone — headless end to end (prd-clone-carries-threads-and-vault-v1
# §4.3, §7.6, test plan 16–18): two sandbox daemons (temp HOMEs,
# air-gapped, loopback) + this checkout's cli/k2.
#
# Covers: preview names only; `clone here` (same box); `clone to` (push A→B)
# and `clone from` (pull A→B) over loopback with --token; .env files held
# back and the D4 confirm refusal; the clone gate (Can clone off → 403
# clone_not_allowed on every door, master switch off → pack refused for a
# Member, the owner never blocked; with Can clone on, which links a Member's
# bundle and pack may follow, and where a Member's pull stops); Owner-only
# settings key and set-can-clone; whoami fields; proposals (a person proposes, lists, denies);
# a passport is refused by the CLI's person guard.
#
# Never prompts: no Touch ID or password path is exercised here (those are
# unit-tested with minted confirms).
#
# Build first:  cargo build -p k2-daemon
# Never touches the real ~/.k2, the production daemon or the keychain.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2="$CLI_UNDER_TEST"
TARGET="${CARGO_TARGET_DIR:-$PROJECT_ROOT/target}"
DAEMON="$TARGET/debug/k2-daemon"
[ -x "$DAEMON" ] || { echo "FAIL: $DAEMON not built (cargo build -p k2-daemon)" >&2; exit 1; }

for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done

pass=0
fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }
expect_eq() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1 (got $(printf %q "$2") want $(printf %q "$3"))"; fi; }
expect_has() { if <<<"$2" grep -Fq -- "$3"; then ok "$1"; else bad "$1 (missing $(printf %q "$3") in $(printf %q "$2"))"; fi; }
expect_not() { if <<<"$2" grep -Fq -- "$3"; then bad "$1 (found $(printf %q "$3"))"; else ok "$1"; fi; }
jget() { python3 -c 'import json,sys; v=json.load(sys.stdin)
for k in sys.argv[1].split("."):
    v = v[int(k)] if isinstance(v, list) else v[k]
print(v if not isinstance(v,(dict,list)) else json.dumps(v))' "$1"; }

SANDBOX="$(mktemp -d /tmp/k2cc-XXXXXX)"
PIDS=()
cleanup() {
    for p in "${PIDS[@]:-}"; do [ -n "$p" ] && kill "$p" 2>/dev/null || true; done
    sleep 0.5
    for p in "${PIDS[@]:-}"; do [ -n "$p" ] && kill -9 "$p" 2>/dev/null || true; done
    if [ "$fail" -ne 0 ]; then
        echo "--- daemon A log tail ---" >&2; tail -30 "$SANDBOX/a/daemon.log" >&2 || true
        echo "--- daemon B log tail ---" >&2; tail -30 "$SANDBOX/b/daemon.log" >&2 || true
    fi
    rm -rf "$SANDBOX"
}
trap cleanup EXIT

start_daemon() {
    local name="$1" home="$SANDBOX/$1/home"
    mkdir -p "$home/tmp" "$home/run"
    TMPDIR="$home/tmp" XDG_RUNTIME_DIR="$home/run" K2_RUNTIME_DIR= HOME="$home" K2_AIRGAP=1 \
        "$DAEMON" > "$SANDBOX/$name/daemon.log" 2>&1 &
    PIDS+=("$!")
    for _ in $(seq 1 150); do
        [ -s "$home/$BRAND_HOME/heartbeat.port" ] && [ -s "$home/$BRAND_HOME/heartbeat.token" ] && break
        sleep 0.2
    done
    [ -s "$home/$BRAND_HOME/heartbeat.port" ] || { bad "daemon $name wrote its port"; exit 1; }
    local port; port="$(cat "$home/$BRAND_HOME/heartbeat.port")"
    for _ in $(seq 1 100); do
        curl -sf "http://127.0.0.1:$port/boot-status" | grep -q '"ready"' && break
        sleep 0.2
    done
    ok "daemon $name up on $port"
}

echo "== two sandbox daemons =="
start_daemon a
start_daemon b
AHOME="$SANDBOX/a/home"; BHOME="$SANDBOX/b/home"
PA="$(cat "$AHOME/$BRAND_HOME/heartbeat.port")"; TA="$(cat "$AHOME/$BRAND_HOME/heartbeat.token")"
PB="$(cat "$BHOME/$BRAND_HOME/heartbeat.port")"; TB="$(cat "$BHOME/$BRAND_HOME/heartbeat.token")"
ka() { HOME="$AHOME" "$K2" "$@"; }
kb() { HOME="$BHOME" "$K2" "$@"; }
post() { curl -s -X POST -H 'Content-Type: application/json' -d "$3" "http://127.0.0.1:$1$2"; }
post_status() { curl -s -o "$SANDBOX/body" -w '%{http_code}' -X POST -H 'Content-Type: application/json' -d "$3" "http://127.0.0.1:$1$2"; }

echo "== workspace on A =="
WS="$AHOME/agents/salesws"
mkdir -p "$WS"
g() { git -C "$WS" -c user.name=t -c user.email=t@t -c commit.gpgsign=false -c init.defaultBranch=main "$@"; }
g init -q
echo "hello from sales" > "$WS/notes.txt"
echo "STRIPE_KEY=sk_live_cc_planted_value_1234" > "$WS/.env"
g add notes.txt
g commit -q -m one
reg="$(post "$PA" "/cli/projects/add-from-path?token=$TA" "$(python3 -c 'import json,sys; print(json.dumps({"path": sys.argv[1]}))' "$WS")")"
expect_has "workspace registered on A" "$reg" "\"path\":\"$WS\""
cd "$WS"

echo "== whoami and defaults =="
who="$(curl -s "http://127.0.0.1:$PA/cli/auth/whoami?token=$TA")"
expect_has "owner canClone" "$who" '"canClone":true'
expect_has "owner clonePersonalComputers" "$who" '"clonePersonalComputers":true'

echo "== preview (names only) =="
pv="$(ka clone preview salesws --json)"
expect_eq "preview resolves the workspace by name" "$(printf '%s' "$pv" | jget workspace.path)" "$WS"
expect_has "the .env file is listed as held back" "$pv" '".env"'
expect_not "no secret value in the preview" "$pv" "sk_live_cc_planted"

echo "== clone here (same box) =="
mkdir -p "$AHOME/copies"
here="$(ka clone here salesws --dest "$AHOME/copies" --yes --json)"
HDEST="$(printf '%s' "$here" | jget destPath)"
expect_eq "here lands under --dest" "$(dirname "$HDEST")" "$AHOME/copies"
expect_eq "workspace file copied" "$(cat "$HDEST/notes.txt")" "hello from sales"
[ ! -e "$HDEST/.env" ] && ok ".env held back by default" || bad ".env travelled without a confirm"
expect_has "the copy is registered on A" "$(curl -s "http://127.0.0.1:$PA/cli/projects/list?token=$TA")" "\"path\":\"$HDEST\""
alias_out="$(ka clone salesws --dest "$AHOME/copies" --yes --json)"
expect_has "bare '$BRAND_CLI clone <ws> --dest' is the here alias" "$alias_out" '"mode": "here"'

echo "== clone to (push A → B) =="
mkdir -p "$BHOME/landed"
to="$(ka clone to "http://127.0.0.1:$PB" salesws --token "$TB" --dest "$BHOME/landed" --yes --json)"
TDEST="$(printf '%s' "$to" | jget destPath)"
expect_eq "push lands on B under --dest" "$(dirname "$TDEST")" "$BHOME/landed"
expect_eq "pushed file" "$(cat "$TDEST/notes.txt")" "hello from sales"
expect_has "registered on B" "$(curl -s "http://127.0.0.1:$PB/cli/projects/list?token=$TB")" "\"path\":\"$TDEST\""
expect_not "no secret value in the push output" "$to" "sk_live_cc_planted"

echo "== clone from (pull A → B) =="
mkdir -p "$BHOME/pulled"
from="$(kb clone from "http://127.0.0.1:$PA:salesws" --token "$TA" --dest "$BHOME/pulled" --yes --json)"
FDEST="$(printf '%s' "$from" | jget destPath)"
expect_eq "pull lands on B under --dest" "$(dirname "$FDEST")" "$BHOME/pulled"
expect_eq "pulled file" "$(cat "$FDEST/notes.txt")" "hello from sales"
[ ! -e "$FDEST/.env" ] && ok ".env held back on pull" || bad ".env travelled on pull"

echo "== D4: .env files need a confirm =="
st="$(post_status "$PA" "/cli/clone/bundle?token=$TA" "{\"project_path\":\"$WS\",\"carry_secrets\":true}")"
expect_eq "carry_secrets without a confirm is 403" "$st" "403"
expect_has "vault_confirm_required (slice A's clone-carry confirm, D4)" "$(cat "$SANDBOX/body")" "vault_confirm_required"

echo "== a vault secret rides as a blank card (no confirm needed) =="
printf 'sk_live_cc_vault_value_5678' | ka vault set CC_API_KEY --scope ws:salesws --kind api_key >/dev/null
pvj="$(ka clone preview salesws --json)"
expect_eq "the preview lists the secret by name" "$(printf '%s' "$pvj" | jget secrets.rows.0.name)" "CC_API_KEY"
expect_not "no secret value in the preview" "$pvj" "sk_live_cc_vault_value"
mkdir -p "$BHOME/carried"
carried="$(ka clone to "http://127.0.0.1:$PB" salesws --token "$TB" --dest "$BHOME/carried" --blank CC_API_KEY --yes --json)"
expect_eq "the choice travelled as blank" "$(printf '%s' "$carried" | jget secrets.CC_API_KEY)" "blank"
expect_has "the blank card waits for the clone's first Thread" "$carried" "CC_API_KEY"
expect_not "no secret value in the push output" "$carried" "sk_live_cc_vault_value"
set +e
ka clone to "http://127.0.0.1:$PB" salesws --token "$TB" --dest "$BHOME/carried" --copy NOPE --yes >/dev/null 2>"$SANDBOX/err"; rc=$?
set -e
expect_eq "an unknown secret name is a usage error" "$rc" "2"

echo "== thread export / import / imports (T4) =="
exp="$(ka thread export salesws --json)"
EXP="$(printf '%s' "$exp" | jget path)"
expect_has "export lands in clone-tmp" "$EXP" "$(brand_shown_home "$AHOME")/clone-tmp/"
[ "$(stat -c '%a' "$EXP" 2>/dev/null || stat -f '%Lp' "$EXP")" = "600" ] && ok "export file is 0600" || bad "export file mode"
imp="$(ka thread import "$EXP" --to "$HDEST" --json)"
expect_has "import answers a report" "$imp" '"report"'
expect_has "imports lists for the workspace" "$(ka thread imports "$HDEST" --json)" '"imports"'

echo "== the clone gate =="
printf 'password1\n' | ka users add mem --password-stdin --keep-password >/dev/null
login="$(post "$PA" "/cli/auth/login" '{"username":"mem","password":"password1"}')"
MEM="$(printf '%s' "$login" | python3 -c 'import json,sys; v=json.load(sys.stdin); print(v.get("token") or v.get("session_token") or "")')"
[ -n "$MEM" ] || { bad "member login on loopback ($login)"; exit 1; }
ok "member logged in"
expect_has "member whoami canClone (default on)" "$(curl -s "http://127.0.0.1:$PA/cli/auth/whoami?token=$MEM")" '"canClone":true'
expect_eq "member previews with Can clone on" "$(post_status "$PA" "/cli/clone/preview?token=$MEM" "{\"project_path\":\"$WS\"}")" "200"
expect_has "member can't copy secrets (D1)" "$(cat "$SANDBOX/body")" '"callerCanCopySecrets":false'
expect_has "set-can-clone off (owner)" "$(ka users set-can-clone mem off)" "Can clone off"
for door in preview bundle pack unpack pack-cleanup; do
    st="$(post_status "$PA" "/cli/clone/$door?token=$MEM" "{\"project_path\":\"$WS\",\"job_id\":\"x\",\"bundle_path\":\"/x\",\"dest_parent\":\"/x\"}")"
    expect_eq "Can clone off: $door refused" "$st" "403"
    if [ "$door" = unpack ]; then
        # Since ed05bb9776 (0.46.20) the Members' files gate (fs_scope)
        # refuses unpack for any Member before the clone gate: it needs an
        # Admin, whatever Can clone says.
        expect_has "Can clone off: unpack needs an Admin (fs_needs_admin)" "$(cat "$SANDBOX/body")" "fs_needs_admin"
    else
        # K5's own link in .k2/skills (k2-cli to k5-cli) is refused as a way
        # into the workspace's config before the clone gate answers: a known
        # fault with a fix of its own on the list ("A Member can't clone a
        # workspace in K5, even with Can clone on"). Red in K5 until it
        # lands, and says so.
        known=""; [ "$BRAND_CLI" = k5 ] && [ "$door" = bundle ] && known="KNOWN RED in brand k5 until its fix lands (\"A Member can't clone a workspace in K5, even with Can clone on\"): "
        expect_has "${known}Can clone off: $door says clone_not_allowed" "$(cat "$SANDBOX/body")" "clone_not_allowed"
    fi
done
st="$(curl -s -o "$SANDBOX/body" -w '%{http_code}' "http://127.0.0.1:$PA/cli/clone/pack-status?token=$MEM&job_id=x")"
expect_eq "Can clone off: pack-status refused" "$st" "403"
expect_has "member whoami canClone off" "$(curl -s "http://127.0.0.1:$PA/cli/auth/whoami?token=$MEM")" '"canClone":false'
set +e
kb clone from "http://127.0.0.1:$PA:salesws" --token "$MEM" --dest "$BHOME/pulled" --yes >/dev/null 2>"$SANDBOX/err"; rc=$?
set -e
expect_eq "CLI pull by a member without Can clone exits 3" "$rc" "3"
expect_has "CLI prints clone_not_allowed" "$(cat "$SANDBOX/err")" "clone_not_allowed"
ka users set-can-clone mem on >/dev/null

echo "== a Member with Can clone on =="
mkdir -p "$BHOME/pulled"
links="$(cd "$WS" && find . -type l | sort | tr '\n' ' ')"
echo "  links in the workspace: ${links:-none}"
mkdir -p "$AHOME/elsewhere"
echo "elsewhere" > "$AHOME/elsewhere/away.txt"
ln -s "$AHOME/elsewhere" "$WS/linked"
expect_eq "member bundles the workspace, its own links included" "$(post_status "$PA" "/cli/clone/bundle?token=$MEM" "{\"project_path\":\"$WS\"}")" "200"
before="$(ls "$BHOME/pulled")"
set +e
kb clone from "http://127.0.0.1:$PA:salesws" --token "$MEM" --dest "$BHOME/pulled" --yes >/dev/null 2>"$SANDBOX/err"; rc=$?
set -e
# The bundle waits in the product's own folder on A, which a Member can't read.
expect_eq "CLI pull by a member stops at the download" "$rc" "3"
expect_has "the refusal's code" "$(cat "$SANDBOX/err")" "fs_outside_workspace"
expect_has "the refusal's hint, not the one of a link that leads out" "$(cat "$SANDBOX/err")" "Ask an Admin or the owner. "
expect_eq "nothing new on B" "$(ls "$BHOME/pulled")" "$before"
# A link to a file outside the workspace stops a member's bundle and pack.
ln -s "$AHOME/elsewhere/away.txt" "$WS/away.txt"
for door in bundle pack; do
    expect_eq "a link out: member's $door refused" "$(post_status "$PA" "/cli/clone/$door?token=$MEM" "{\"project_path\":\"$WS\"}")" "403"
    expect_has "a link out: $door says where it leads" "$(cat "$SANDBOX/body")" "outside_workspace"
done
# Copying the vault secret would ask for the owner's confirm, so it rides as a blank card.
owned="$(kb clone from "http://127.0.0.1:$PA:salesws" --token "$TA" --dest "$BHOME/pulled" --blank CC_API_KEY --yes --json)"
ODEST="$(printf '%s' "$owned" | jget destPath)"
expect_eq "the owner's pull takes the linked file" "$(cat "$ODEST/away.txt")" "elsewhere"
[ ! -e "$ODEST/linked" ] && ok "a linked folder outside stays behind" || bad "a linked folder outside travelled"
for l in $links; do
    real="$(python3 -c 'import os,sys; r=os.path.realpath; print(os.path.relpath(r(sys.argv[2]), r(sys.argv[1])))' "$WS" "$WS/$l")"
    [ -e "$ODEST/$real" ] && ok "$real, which $l leads to, came along" || bad "$real, which $l leads to, is missing in the pull"
done
rm "$WS/away.txt" "$WS/linked"

echo "== master switch =="
st="$(post_status "$PA" "/cli/settings/update?token=$MEM" '{"allowClonePersonalComputers":false}')"
expect_eq "a Member can't flip the master switch" "$st" "403"
st="$(post_status "$PA" "/cli/settings/update?token=$TA" '{"allowClonePersonalComputers":false}')"
expect_eq "the owner turns it off" "$st" "200"
st="$(post_status "$PA" "/cli/clone/pack?token=$MEM" "{\"project_path\":\"$WS\"}")"
expect_eq "switch off: member pack refused" "$st" "403"
expect_has "clone_personal_computers_off" "$(cat "$SANDBOX/body")" "clone_personal_computers_off"
expect_eq "switch off: member preview still allowed" "$(post_status "$PA" "/cli/clone/preview?token=$MEM" "{\"project_path\":\"$WS\"}")" "200"
expect_has "member whoami clonePersonalComputers off" "$(curl -s "http://127.0.0.1:$PA/cli/auth/whoami?token=$MEM")" '"clonePersonalComputers":false'
st="$(post_status "$PA" "/cli/clone/pack?token=$TA" "{\"project_path\":\"$WS\"}")"
expect_eq "switch off: the owner is never blocked" "$st" "200"
st="$(post_status "$PA" "/cli/users/set-can-clone?token=$MEM" '{"username":"mem","canClone":true}')"
expect_eq "set-can-clone is owner-only" "$st" "403"
post "$PA" "/cli/settings/update?token=$TA" '{"allowClonePersonalComputers":true}' >/dev/null

echo "== proposals (a person) =="
prop="$(ka clone propose --to here --workspace salesws --why "a spare copy" --skip STRIPE_KEY --json)"
PID_="$(printf '%s' "$prop" | jget proposal.id)"
expect_eq "proposal held" "$(printf '%s' "$prop" | jget status)" "held"
expect_has "listed" "$(ka clone proposals)" "$PID_"
expect_has "denied" "$(ka clone deny "$PID_" --reason "not now")" "$PID_ denied"
expect_eq "listed with --all" "$(ka clone proposals --all --json | jget proposals.0.status)" "denied"

echo "== agents can't clone =="
set +e
HOME="$AHOME" K2_HOOK_TOKEN="fake.passport" "$K2" clone here salesws --dest "$AHOME/copies" --yes >/dev/null 2>"$SANDBOX/err"; rc=$?
set -e
expect_eq "a passport is refused by the CLI" "$rc" "3"
expect_has "clone_agents_propose" "$(cat "$SANDBOX/err")" "clone_agents_propose"

echo
echo "clone_cli_headless: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
