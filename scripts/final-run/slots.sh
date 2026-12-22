# slots.sh: the per-node slots and the job pools of a final run (sourced by final-run.sh; the
# selftest runs them alone). Needs OUT and log(); FR_NODE_SLOTS caps every node's share.
node_share() {
    local n; n=$(python3 -c '
import json, sys
try: d = json.load(open(sys.argv[1]))
except Exception: print(1); sys.exit()
for x in d.get("nodes", []):
    if x.get("name") == sys.argv[2]:
        print(max(1, int((x.get("grant") or {}).get("maxParallel") or 1))); sys.exit()
print(1)' "$OUT/nodes.json" "$1" 2>/dev/null)
    [ -n "${FR_NODE_SLOTS:-}" ] && [ "${n:-1}" -gt "$FR_NODE_SLOTS" ] && n=$FR_NODE_SLOTS
    echo "${n:-1}"
}
# slot_take <node> <job name>: a slot of this run on that node (waits here while all are taken); prints its entry.
slot_take() {
    local node="$1" name="$2" share t0=$SECONDS d="$OUT/slots/$1" have
    share=$(node_share "$node"); mkdir -p "$d"
    while :; do
        if mkdir "$d.lock" 2>/dev/null; then
            have=$(find "$d" -mindepth 1 -maxdepth 1 | wc -l | tr -d ' ')
            if [ "$have" -lt "$share" ]; then : > "$d/$name"; rmdir "$d.lock"; break; fi
            rmdir "$d.lock"
        fi
        sleep "${FR_SLOT_POLL:-10}"
    done
    [ "${FR_HOLD_LOG:-1}" = 1 ] && [ $((SECONDS - t0)) -gt 0 ] && printf '%s\t%s\t%s\n' "$name" "$node" "$((SECONDS - t0))" >> "$OUT/holds.tsv"
    echo "$d/$name"
}
# slot_mark <node> <job name>: a job K5 placed there itself (a build) counts in the node's slots.
slot_mark() { [ -n "$1" ] && mkdir -p "$OUT/slots/$1" && : > "$OUT/slots/$1/$2"; return 0; }
slot_give() { rm -f "$OUT/slots/"*"/$1"; }
pool_take() { # pool_take <brand> <group>: the next unclaimed line, claimed (mkdir is atomic); 1 when none is left
    local f="$OUT/pool/$1-$2" line
    while IFS= read -r line; do
        mkdir "$f.claims/${line%%|*}" 2>/dev/null && { echo "$line"; return 0; }
    done < "$f"
    return 1
}
