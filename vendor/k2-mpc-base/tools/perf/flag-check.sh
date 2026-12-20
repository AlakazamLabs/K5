#!/bin/sh
# Every command line of the scripts that run the performance harness, checked against the harness:
# each command's flags as the scripts give them are taken (`MPC_PERF_FLAGS_ONLY=1`: the harness's
# flag check, then exit 0 without measuring), and a flag the command doesn't read is refused
# (exit 2, named). So a script given a new flag, or a command that drops one the scripts use,
# fails here, not in a measurement that quietly ignores it (tools/README.md, "Performance
# harness").
#
#   sh tools/perf/flag-check.sh BIN [SCRIPT...]
#
# BIN: a k2-mpc-perf binary of this tree. SCRIPTs (default: the scripts below) are read, not run:
# each line that names a harness command (continuation lines joined) gives that command and the
# flags after it, with
#   - a variable the script sets to flags (`CAPS="--slow-cap-s ..."`) read as those flags;
#   - `"$@"` after a `set -- --flag ...` within the three lines before: those flags;
#   - `"$@"` in a function's body: the flags of every line that calls the function;
#   - a call of a function whose body runs the harness with `"$@"` and flags of its own (many-places.sh's
#     `m_run` adds `--work`): those flags too.
# Then two lines that must be refused, a misspelt flag and another command's, are checked to be,
# by name. Exit 0 when every line is taken and both are refused; 1 otherwise; 2 usage.
set -u
export LC_ALL=C
BIN=${1:?usage: flag-check.sh BIN [SCRIPT...]}; shift
[ -x "$BIN" ] || { echo "flag-check: no binary $BIN" >&2; exit 2; }
[ $# -gt 0 ] || set -- tools/perf/many-places.sh tools/perf/pair.sh tools/perf/store-spread.sh \
  tools/perf/engines.sh tools/tests/paste-rows.sh
# the harness's commands, from main()'s dispatch (`"name" => ...`)
CMDS=$(awk '/^fn main\(\) \{/ { m = 1 } m && /^}/ { m = 0 } m' tools/perf/src/main.rs | sed -n 's/^ *"\([a-z][a-z0-9-]*\)" => .*/\1/p' | sort -u | tr '\n' ' ')
[ -n "$CMDS" ] || { echo "flag-check: no command found in tools/perf/src/main.rs" >&2; exit 2; }
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
n=0; bad=0
for s in "$@"; do
  [ -f "$s" ] || { echo "flag-check: no script $s" >&2; exit 2; }
  # one `COMMAND FLAG...` a line, each with the script line it came from
  awk -v cmds="$CMDS" -v file="$s" '
    function flags(t,   out, w, i, n) {
      n = split(t, w, /[ \t"=]+/); out = ""
      for (i = 1; i <= n; i++) if (w[i] ~ /^--[a-z][a-z0-9-]*$/) out = out " " w[i]
      return out
    }
    BEGIN { split(cmds, c, " "); for (i in c) iscmd[c[i]] = 1 }
    # continuation lines joined; comments left out
    { line = $0; while (line ~ /\\$/ && (getline nxt) > 0) { sub(/\\$/, "", line); line = line " " nxt } }
    line ~ /^[ \t]*#/ { next }
    { L[++nl] = line; at[nl] = FNR }
    END {
      # variables set to flags, and functions (`name() {` at the margin, to the `}` at the margin)
      for (i = 1; i <= nl; i++) {
        if (match(L[i], /^[ \t]*[A-Z_][A-Z0-9_]*="--/)) { v = L[i]; sub(/^[ \t]*/, "", v); name = v; sub(/=.*/, "", name); var[name] = flags(substr(v, length(name) + 2)) }
        if (match(L[i], /^[a-z_][a-z0-9_]*\(\) *\{/)) { f = L[i]; sub(/\(.*/, "", f); cur = f }
        fn[i] = cur
        if (cur != "" && L[i] ~ /"\$@"/ && !(cur in own)) own[cur] = flags(L[i])
        if (L[i] ~ /^\}/) cur = ""
      }
      for (i = 1; i <= nl; i++) {
        t = L[i]
        for (name in var) gsub("\\$\\{?" name "(:-[^}]*)?\\}?", var[name], t)
        n = split(t, w, /[ \t"]+/); cmd = ""
        # the command a binary runs: after its path (a $ or a / in it), or after the BUILD of m_run
        for (k = 2; k <= n; k++) if ((w[k] in iscmd) && (w[k - 1] ~ /[$\/]/ || (k > 2 && w[k - 2] == "m_run"))) { cmd = w[k]; break }
        if (cmd == "") continue
        rest = ""; for (j = k + 1; j <= n; j++) rest = rest " " w[j]
        got = flags(rest)
        if (t ~ /"\$@"/) {
          # flags set just before, or those of the lines that call this function
          for (j = i - 1; j >= i - 3 && j >= 1; j--) if (L[j] ~ /^[ \t]*set -- /) { got = got flags(L[j]); break }
          if (fn[i] != "") for (j = 1; j <= nl; j++) if (j != i && L[j] ~ ("(^|[ \t;|&(])" fn[i] " ")) got = got flags(L[j])
        }
        # a call of a function whose body runs the harness on "$@" with flags of its own
        for (f2 in own) if (f2 != fn[i] && L[i] ~ ("(^|[ \t;|&(])" f2 " ")) got = got own[f2]
        print file ":" at[i] "|" cmd "|" got
      }
    }' "$s" >> "$T/lines"
done
[ -s "$T/lines" ] || { echo "flag-check: no harness command line found in: $*"; exit 1; }
# each line: the command with its flags (each given a value), the flag check alone
while IFS='|' read -r where cmd fl; do
  set --; for f in $fl; do set -- "$@" "$f" x; done
  out=$(MPC_PERF_FLAGS_ONLY=1 "$BIN" "$cmd" "$@" 2>&1); r=$?
  n=$((n + 1))
  [ "$r" = 0 ] || bad=$((bad + 1))
  echo "flag-check: rc $r | $where | $cmd$fl | $out"
done < "$T/lines"
lbad=$bad
# and refused, by name: a misspelt flag, and another command's
for refused in "manyplaces-rebuild --writers-mx x|--writers-mx" "manyplaces-multi --typist x|--typist"; do
  line=${refused%|*}; want=${refused#*|}
  # shellcheck disable=SC2086
  out=$(MPC_PERF_FLAGS_ONLY=1 "$BIN" $line 2>&1); r=$?
  case $out in *"$want: not a flag of"*) named=1 ;; *) named=0 ;; esac
  echo "flag-check: refused rc $r named $named | $line | $out"
  [ "$r" = 2 ] && [ "$named" = 1 ] || bad=$((bad + 1))
done
echo "=== RESULT flag-check: $n script lines, $((n - lbad)) taken, both refusals $([ "$bad" = "$lbad" ] && echo named || echo NOT named): $([ "$bad" = 0 ] && echo GREEN || echo RED)"
[ "$bad" = 0 ]
