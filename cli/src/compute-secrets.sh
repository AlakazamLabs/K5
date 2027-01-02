# k2 compute secrets (alias: keys): which secrets a workspace's compute jobs
# get on which nodes. Names and machines, never a value. An agent's `add`
# files one card for the whole list; a person's shows the list, asks for one
# confirm and shares it. The daemon does all the checking.
_compute_secrets_usage() {
    cat <<'EOF'
%include cli/text/help/compute/secrets.txt
EOF
}

# _compute_secrets_call METHOD PATH PAYLOAD: _compute_call, with words of its
# own for a server that doesn't know these routes yet.
_compute_secrets_call() {
    _compute_split "$(_compute_send "$@")"
    [ "$_CP_STATUS" = "200" ] && return 0
    case "$_CP_STATUS:$_CP_BODY" in
        404:*"route not found"*|404:*'"route_unclassified"'*|403:*"this route isn't open to agents"*)
            echo "old_server: this server's K2 is older than 0.47.9 and has no list of compute secrets; update it (k2 update), or share one at a time:" >&2
            echo "  the owner:  k2 vault grant NAME --scope ws:<workspace> --to compute:<workspace>/<node> --as env" >&2
            echo "  an agent:   k2 permission request vault.grant-compute secret=NAME node=<node> --why \"…\"" >&2
            exit 3 ;;
    esac
    _compute_fail "$_CP_STATUS" "$_CP_BODY" 3
}

# _compute_secrets_confirm PLAN BY: the owner's one confirm for the list, where
# the list was made. BY=owner on this computer: as every vault step here (the
# vault socket). A login, or a server elsewhere: that server asks for the
# sign-in password, over the same connection with the same token. Prints the
# token.
_compute_secrets_confirm() {
    local plan="$1" by="$2"
    if [ "$by" != login ] && [ "${_K2_FORCE_TCP:-}" != 1 ] && _k2_url_is_literal_loopback "$BASE_URL"; then
        _vault_confirm_token compute-secrets-add "$plan" ""
        return
    fi
    _k2_password_transport_ok
    _compute_split "$(_compute_send POST /cli/vault/confirm/start "$(_compute_json K2_CJ_action=compute-secrets-add K2_CJ_secretId="$plan")" tcp)"
    [ "$_CP_STATUS" = "200" ] || _compute_fail "$_CP_STATUS" "$_CP_BODY"
    local method login server pw="" body
    { IFS= read -r method; IFS= read -r login; IFS= read -r server; } < <(printf '%s' "$_CP_BODY" | python3 -c '
import json, sys
v = json.load(sys.stdin)
m = v.get("methods") or []
print(next((x for x in ("connect-password", "owner-login-password") if x in m), ""))
print(v.get("login") or "")
print(v.get("server") or "this server")')
    if [ -z "$method" ]; then
        echo "no_confirm_method: this needs an owner login's sign-in password there: sign in with your own login, or run it in a terminal on that server" >&2
        exit 3
    fi
    # Several owner logins there: which one, as at every vault step.
    if [ "$method" = owner-login-password ] && [ -z "$login" ]; then
        printf 'Which owner login on that server (k2 users lists them): ' >&2
        IFS= read -r login || login=""
    fi
    if [ -t 0 ]; then
        _k2_read_hidden pw "Sign-in password${login:+ for $login} on ${server}: "
    else
        IFS= read -r pw || [ -n "$pw" ] || pw=""
    fi
    [ -n "$pw" ] || { echo "usage: this needs your sign-in password" >&2; exit 2; }
    # The password goes to python on stdin, never argv or the environment.
    body="$(printf '%s' "$pw" | python3 -c '
import json, sys
o = {"action": "compute-secrets-add", "secretId": sys.argv[1], "method": sys.argv[2], "password": sys.stdin.read()}
if sys.argv[2] == "owner-login-password" and sys.argv[3]: o["username"] = sys.argv[3]
print(json.dumps(o))' "$plan" "$method" "$login")"
    pw=""
    _compute_split "$(_compute_send POST /cli/vault/confirm/finish "$body" tcp)"
    body=""
    [ "$_CP_STATUS" = "200" ] || _compute_fail "$_CP_STATUS" "$_CP_BODY"
    printf '%s' "$_CP_BODY" | _vault_token_out
}

cmd_compute_secrets() {
    local sub="${1:-list}"
    case "$sub" in
        list|ls|add|remove|rm|change) [ $# -eq 0 ] || shift ;;
        -*) sub=list ;;
        *) echo "usage: k2 compute secrets [list] | add NAME[,NAME…]@node[,node…]… | remove NAME[,NAME…]@node[,node…]… | change NAME" >&2; exit 2 ;;
    esac
    [ "$sub" = ls ] && sub=list
    [ "$sub" = rm ] && sub=remove
    if [ "$sub" = change ]; then
        # One value, kept in the vault: a job reads the newest when it starts.
        { [ $# -ge 1 ] && [ -n "${1:-}" ] && [ "${1#-}" = "$1" ]; } || { echo "usage: k2 compute secrets change NAME (the new value as k2 vault rotate takes it)" >&2; exit 2; }
        ( cmd_vault rotate "$@" ) || exit $?
        echo "Every machine $1 is shared with has the new value from the next job on (k2 compute secrets lists them)." >&2
        return 0
    fi
    local workspace="" node="" why="" to="" as_json=0 groups=()
    while [ $# -gt 0 ]; do
        case "$1" in
            --workspace) _need_value "$@"; workspace="${2:-}"; shift 2 ;;
            --node) _need_value "$@"; node="${2:-}"; shift 2 ;;
            --why) _need_value "$@"; why="${2:-}"; shift 2 ;;
            --to) _need_value "$@"; to="${2:-}"; shift 2 ;;
            --json) as_json=1; shift ;;
            -*) echo "k2 compute secrets $sub: unknown flag '$1' (k2 compute secrets --help)" >&2; exit 2 ;;
            *) groups+=("$1"); shift ;;
        esac
    done
    # A flag of another verb is a mistake, not nothing.
    local stray=""
    [ "$sub" = list ] || [ -z "$node" ] || stray="--node"
    [ "$sub" = add ] || [ -z "$why" ] || stray="--why"
    [ "$sub" = add ] || [ -z "$to" ] || stray="--to"
    [ -z "$stray" ] || { echo "k2 compute secrets $sub takes no $stray (k2 compute secrets --help)" >&2; exit 2; }
    local ws
    ws="$(_compute_ws "$workspace")"
    if [ "$sub" = list ]; then
        [ ${#groups[@]} -eq 0 ] || { echo "usage: k2 compute secrets [list] [--node N] [--workspace WS] [--json]" >&2; exit 2; }
        local q=""
        [ -n "$ws" ] && q="workspace=$(urlencode "$ws")"
        [ -n "$node" ] && q="${q:+$q&}node=$(urlencode "$node")"
        _compute_secrets_call GET /cli/compute/secrets "$q"
        [ "$as_json" = "1" ] && { printf '%s\n' "$_CP_BODY"; exit 0; }
        printf '%s' "$_CP_BODY" | python3 -c '
import json, sys
v = json.load(sys.stdin)
rows = v.get("shares") or []
if not rows:
    print("%s: no secret is shared with its compute jobs" % v.get("workspace"))
for r in rows:
    where = {"all": "every node this server owns", "node": r.get("node")}.get(r.get("on")) or r.get("node")
    extra = []
    if r.get("nodeState") not in (None, "active"): extra.append(r["nodeState"])
    if r.get("owner"): extra.append("a machine of " + r["owner"])
    if r.get("expiresAt"): extra.append("until " + r["expiresAt"])
    print("%-28s %-16s %-24s $%s  by %s, %s%s" % (r.get("secret"), r.get("scope") or "", where, r.get("env") or "", r.get("by"), str(r.get("at") or "")[:10], "  (%s)" % ", ".join(extra) if extra else ""))'
        return 0
    fi
    [ ${#groups[@]} -gt 0 ] || { echo "usage: k2 compute secrets $sub NAME[,NAME…]@node[,node…]… (repeat it for an uneven list)" >&2; exit 2; }
    local shares
    shares="$(python3 -c 'import json,sys; print(json.dumps(sys.argv[1:]))' "${groups[@]}")"
    if [ "$sub" = remove ]; then
        _compute_secrets_call POST /cli/compute/secrets/remove "$(_compute_json K2_CJ_workspace="$ws" K2_CJ_shares_j="$shares")"
        [ "$as_json" = "1" ] && { printf '%s\n' "$_CP_BODY"; exit 0; }
        printf '%s' "$_CP_BODY" | python3 -c '
import json, sys
v = json.load(sys.stdin)
for r in v.get("removed") or []:
    print("removed %s on %s" % (r["secret"], r["node"]))
run = v.get("running") or []
if run:
    print("still running with it: %s (they keep what they got; the next job gets nothing)" % ", ".join("%s on %s" % (j.get("short"), j.get("node")) for j in run))'
        return 0
    fi
    _compute_secrets_call POST /cli/compute/secrets/add "$(_compute_json K2_CJ_workspace="$ws" K2_CJ_shares_j="$shares" K2_CJ_why="$why" K2_CJ_to="$to")"
    local plan
    plan="$(printf '%s' "$_CP_BODY" | python3 -c 'import json,sys; print(json.load(sys.stdin).get("plan") or "")')"
    if [ -n "$plan" ]; then
        # A person: the whole list first, then one confirm for it.
        printf '%s' "$_CP_BODY" | python3 -c '
import json, sys
v = json.load(sys.stdin)
p = lambda s: print(s, file=sys.stderr)
p("Share with the compute jobs of %s: %s (list %s)" % (v["workspace"], v["size"], v["code"]))
for i, r in enumerate(v["list"], 1): p("  %d. %s" % (i, r))
if v.get("owners"): p(v["owners"])
if v.get("there"): p("There already: " + ", ".join(v["there"]))'
        local tok by
        by="$(printf '%s' "$_CP_BODY" | python3 -c 'import json,sys; print(json.load(sys.stdin).get("confirmBy") or "")')"
        tok="$(_compute_secrets_confirm "$plan" "$by")" || exit $?
        _compute_call POST /cli/compute/secrets/add "$(_compute_json K2_CJ_plan="$plan" K2_CJ_confirmToken="$tok")"
        tok=""
    fi
    [ "$as_json" = "1" ] && { printf '%s\n' "$_CP_BODY"; exit 0; }
    printf '%s' "$_CP_BODY" | python3 -c '
import json, sys
v = json.load(sys.stdin)
st = v.get("status")
if st == "pending":
    print("Asked: %s" % v.get("text"))
    print("Card %s waits for %s. You get a message when it is answered; then run your job." % (v.get("id"), v.get("approvers") or "the owner"))
elif st == "already_pending":
    print("This list is asked already: card %s waits for an answer." % v.get("id"))
elif st == "already_done" or v.get("made") == 0:
    print("All of it is shared already. Nothing to do.")
else:
    n = v.get("made")
    print("%s %s shared with the compute jobs of %s, until someone removes %s:" % (n, "share" if n == 1 else "shares", v.get("workspace"), "it" if n == 1 else "them"))
    for r in v.get("list") or []: print("  " + r)'
}

