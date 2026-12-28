# shellcheck shell=bash
# release-upload.sh — Step 9's GitHub release, its files sent by a few
# workers of our own with a bounded retry (0.47.6). Sourced by release.sh;
# bash 3.2-safe; sets no shell options.
#
#   k2_gh_release_upload <tag> <repo> <notes-file> [<gh flag>…] -- <file>…
#
# What `gh release create <tag> <files…>` did, in the same order: the
# release is made as a draft (nobody sees it, no "published" event), every
# file is uploaded to it, the uploads are checked, and only then is it
# published, with the same flags (GH_LATEST_FLAG). The differences:
#  - K2_RELEASE_UPLOAD_WORKERS (1 to 8: GitHub's secondary rate limits; not
#    set: chosen from the line) upload at once, largest files first, each
#    worker taking the next-largest file whenever its queue is the lightest
#    (gh uploads 5 at a time, in the order given). Chosen from the line: one
#    file of at least 16 MB goes up alone and is timed, then one worker per
#    4 Mbit/s, 1 to 6 (GitHub drops an upload that gets too thin a share of a
#    slow line: HTTP 408);
#  - a file whose upload fails is sent again, up to
#    K2_RELEASE_UPLOAD_ATTEMPTS times (default 3), K2_RELEASE_UPLOAD_RETRY_SECS
#    apart (default 5, then double), replacing a half-uploaded asset
#    (--clobber). What several workers couldn't send, one worker tries once
#    more; a file that still fails then fails the step;
#  - the files' asset names (their basenames, as GitHub would write them)
#    must be unique, checked before the draft is made;
#  - before publishing, the draft must list exactly these names, each
#    "uploaded" (not a half-uploaded "starter"), with the file's size and,
#    when GitHub gives one, its sha256 digest (a file named "path#label" is
#    read at its path); and fewer than 100 assets (gh lists 100 at most);
#  - one file that fails for good stops the other workers' next uploads.
#
# A failure, Ctrl-C or TERM (k2_upload_kill, from release.sh's EXIT trap)
# leaves the draft where it is, unpublished, with what it holds: 1.4 GB on a
# slow line is hours. The next run finds it and sends only what is missing or
# different: a file whose size and sha256 GitHub gives as the file's stays,
# anything else (no sha256, a half-uploaded asset, other bytes) is sent again.
# Nothing here ever deletes a release, a draft or a tag. An asset on the
# draft that isn't among the files stops the step and is named: the
# draft is not published with it, and not thrown away for it. So a tree that
# changed after an upload leaves nothing behind: a file of the older tree is
# replaced when the name is still one of the release's, and stops the step
# when it isn't. A version that is given up keeps its draft, which nobody
# but the repo's writers sees; every later release names it at its end.
# K2_GH_BIN: the gh CLI (tests stub it).
#
# Before the call, release.sh decides between this and the one-shot `gh
# release create` with K2_RELEASE_UPLOAD_PARALLEL (1, the default | 0).

K2_UPLOAD_PIDS=""
K2_UPLOAD_DRAFT_TAG=""
K2_UPLOAD_DRAFT_REPO=""
K2_UPLOAD_SD=""

_k2up_gh() { "${K2_GH_BIN:-gh}" "$@"; }

# The size of a file given as "path" or "path#label".
_k2up_size() { local f="${1%%#*}"; wc -c < "$f" | tr -d ' '; }

# TERM to the tree, up to 3 s, then KILL to what is left (never an
# unbounded wait in an EXIT trap).
_k2up_tree_pids() {
    local kid
    printf '%s\n' "$1"
    for kid in $(pgrep -P "$1" 2>/dev/null); do _k2up_tree_pids "$kid"; done
}
_k2up_kill_tree() {
    local pid="$1" pids p i=0 alive
    pids="$(_k2up_tree_pids "$pid")"
    for p in $pids; do kill "$p" 2>/dev/null || true; done
    while [ "$i" -lt 30 ]; do
        alive=""
        for p in $pids; do kill -0 "$p" 2>/dev/null && alive="$alive $p"; done
        [ -n "$alive" ] || return 0
        sleep 0.1
        i=$((i + 1))
    done
    pids="$pids $(_k2up_tree_pids "$pid")"
    for p in $pids; do kill -9 "$p" 2>/dev/null || true; done
    return 0
}

# What to do with a draft that stays.
_k2up_kept() {
    echo "  The unpublished draft $1 stays, with what it holds. Run the release again (K2_RELEASE_RESUME): Step 9 then sends only what is missing or different."
    echo "  To give this version up instead: gh release delete $1 --repo $2 --yes (it keeps the tag)."
}

# The EXIT trap: stop the upload workers (and the uploads they run), remove
# the temp dir. The draft stays.
k2_upload_kill() {
    local p
    for p in $K2_UPLOAD_PIDS; do _k2up_kill_tree "$p"; done
    for p in $K2_UPLOAD_PIDS; do wait "$p" 2>/dev/null || true; done
    K2_UPLOAD_PIDS=""
    if [ -n "$K2_UPLOAD_DRAFT_TAG" ]; then
        { echo "  Step 9 stopped."; _k2up_kept "$K2_UPLOAD_DRAFT_TAG" "$K2_UPLOAD_DRAFT_REPO"; } >&2
        K2_UPLOAD_DRAFT_TAG=""
    fi
    if [ -n "$K2_UPLOAD_SD" ]; then rm -rf "$K2_UPLOAD_SD"; K2_UPLOAD_SD=""; fi
    return 0
}

# _k2up_check <mode> <list> [<assets.json>]: the asset names, sizes and
# sha256s of the files in <list> (one "path" or "path#label" per line).
#   names   0 = every asset name is unique
#   draft   0 = <assets.json> (gh release view --json assets) is exactly
#           these assets, each uploaded, the size and (when given) digest
#           matching
#   have    prints the number (0 = the first line of <list>) of every file
#           <assets.json> already holds, uploaded, size and sha256 its own;
#           1 = it holds an asset that isn't in <list>, named on stderr
# Prints what is wrong.
_k2up_check() {
    python3 -I - "$@" <<'CHECK'
import hashlib, json, os, re, sys
mode, lst = sys.argv[1], sys.argv[2]
def gh_name(path):
    # GitHub writes characters outside these as "." in an asset's name.
    return re.sub(r"[^A-Za-z0-9._+@-]", ".", os.path.basename(path))
want = {}
order = []
dups = []
for line in open(lst, encoding="utf-8"):
    line = line.rstrip("\n")
    if not line:
        continue
    path = line.split("#", 1)[0]
    n = gh_name(path)
    if n in want:
        dups.append(n)
    want[n] = path
    order.append(n)
if dups:
    print("  ✗ two files would have the same asset name: %s" % ", ".join(sorted(set(dups))))
    sys.exit(1)
if mode == "names":
    sys.exit(0)
assets = json.load(open(sys.argv[3])).get("assets") or []
def sha(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for b in iter(lambda: f.read(1 << 20), b""):
            h.update(b)
    return h.hexdigest()
if mode == "have":
    byname = {a.get("name"): a for a in assets}
    foreign = sorted(set(byname) - set(want))
    if len(byname) != len(assets) or len(assets) >= 100:
        sys.exit("  ✗ the draft's list can't be relied on: %d files, %d names (gh shows 100 at most)" % (len(assets), len(byname)))
    for n in foreign:
        print("  ✗ %s is on the draft and is none of this release's files" % n, file=sys.stderr)
    for i, n in enumerate(order):
        a = byname.get(n)
        if a and a.get("state", "uploaded") == "uploaded" and a.get("size") == os.path.getsize(want[n]) \
                and (a.get("digest") or "") == "sha256:" + sha(want[n]):
            print(i)
    sys.exit(1 if foreign else 0)
bad = []
if len(assets) >= 100:
    bad.append("the draft lists %d assets: gh shows 100 at most, so it can't be checked" % len(assets))
got = {}
for a in assets:
    if a.get("name") in got:
        bad.append("asset %s is listed twice" % a.get("name"))
    got[a.get("name")] = a
for n, path in sorted(want.items()):
    a = got.get(n)
    if a is None:
        bad.append("%s is missing" % n)
        continue
    if a.get("state", "uploaded") != "uploaded":
        bad.append("%s is %s, not uploaded" % (n, a.get("state")))
    size = os.path.getsize(path)
    if a.get("size") != size:
        bad.append("%s is %s bytes, the file %d" % (n, a.get("size"), size))
    dg = a.get("digest") or ""
    if dg.startswith("sha256:"):
        if dg[7:] != sha(path):
            bad.append("%s's sha256 on GitHub is not the file's" % n)
for n in sorted(set(got) - set(want)):
    bad.append("%s is on the draft but was not sent" % n)
for b in bad:
    print("  ✗ " + b)
sys.exit(1 if bad else 0)
CHECK
}

# _k2up_one <tag> <repo> <file> <status-dir> <n>: one file, with retries.
_k2up_one() {
    local tag="$1" repo="$2" f="$3" sd="$4" n="$5" try=1 tries wait_s rc
    tries="${K2_RELEASE_UPLOAD_ATTEMPTS:-3}"
    wait_s="${K2_RELEASE_UPLOAD_RETRY_SECS:-5}"
    while :; do
        rc=0
        if [ "$try" = 1 ] && [ ! -e "$sd/$n.there" ]; then
            _k2up_gh release upload "$tag" "$f" --repo "$repo" > "$sd/$n.out" 2>&1 || rc=$?
        else
            # A failed upload can leave a broken asset under the name, and
            # an earlier run's draft another file.
            _k2up_gh release upload "$tag" "$f" --repo "$repo" --clobber > "$sd/$n.out" 2>&1 || rc=$?
        fi
        if [ "$rc" = 0 ]; then
            echo "$try" > "$sd/$n.ok"
            [ "$try" = 1 ] || echo "  uploaded ${f%%#*} (attempt $try)"
            return 0
        fi
        if [ "$try" -ge "$tries" ]; then
            echo "  ✗ upload of ${f%%#*} failed $try time(s): $(tail -c 300 "$sd/$n.out" | tr '\n' ' ')" >&2
            echo "$try" > "$sd/$n.failed"
            # The other workers stop after the file they are at.
            : > "$sd/abort"
            return 1
        fi
        echo "  upload of ${f%%#*} failed (attempt $try of $tries): $(tail -c 200 "$sd/$n.out" | tr '\n' ' '); again in ${wait_s}s" >&2
        sleep "$wait_s"
        wait_s=$((wait_s * 2))
        try=$((try + 1))
    done
}

# _k2up_pass <workers> <file number>…: those files to the draft, largest first,
# each to the worker with the fewest bytes so far. Reads tag, repo, sd and
# files of k2_gh_release_upload. 0 = every one is up.
_k2up_pass() {
    local workers="$1" i w best size n p bad=0
    shift
    local -a load=() queue=()
    rm -f "$sd/abort"
    i=0
    while [ "$i" -lt "$workers" ]; do load[$i]=0; queue[$i]=""; i=$((i + 1)); done
    while IFS=$'\t' read -r size n; do
        [ -n "$n" ] || continue
        best=0 w=1
        while [ "$w" -lt "$workers" ]; do
            [ "${load[$w]}" -lt "${load[$best]}" ] && best=$w
            w=$((w + 1))
        done
        load[$best]=$(( ${load[$best]} + size ))
        queue[$best]="${queue[$best]} $n"
    done < <(for n in "$@"; do printf '%s\t%s\n' "$(_k2up_size "${files[$n]}")" "$n"; done | sort -t "$(printf '\t')" -k1,1nr -k2,2n)
    K2_UPLOAD_PIDS=""
    i=0
    while [ "$i" -lt "$workers" ]; do
        if [ -n "${queue[$i]}" ]; then
            (
                rc=0
                for n in ${queue[$i]}; do
                    [ ! -e "$sd/abort" ] || { rc=1; break; }
                    _k2up_one "$tag" "$repo" "${files[$n]}" "$sd" "$n" || rc=1
                done
                exit "$rc"
            ) &
            K2_UPLOAD_PIDS="$K2_UPLOAD_PIDS $!"
        fi
        i=$((i + 1))
    done
    for p in $K2_UPLOAD_PIDS; do wait "$p" || bad=1; done
    K2_UPLOAD_PIDS=""
    return "$bad"
}

# _k2up_left: the numbers of the files not up yet, in one line.
_k2up_left() {
    local i=0
    while [ "$i" -lt "${#files[@]}" ]; do
        [ -f "$sd/$i.ok" ] || printf '%s ' "$i"
        i=$((i + 1))
    done
}

# Seconds since the epoch (a function so tests can drive a fake clock).
_k2up_now() { date +%s; }

# _k2up_measure <file number>…: sends the smallest of them that is at least 16 MB
# (else the largest) alone and sets K2_UPLOAD_WORKERS_NOW from how long it took.
# A file that needed a second try says the line is bad: 1 worker. 1 = it could
# not be sent at all.
_k2up_measure() {
    local n size pick="" picksize=0 t0 secs mbit min="${K2_RELEASE_UPLOAD_MEASURE_BYTES:-16777216}"
    for n in "$@"; do
        size="$(_k2up_size "${files[$n]}")"
        if [ -z "$pick" ] || { [ "$picksize" -lt "$min" ] && [ "$size" -gt "$picksize" ]; } \
            || { [ "$size" -ge "$min" ] && [ "$size" -lt "$picksize" ]; }; then pick="$n" picksize="$size"; fi
    done
    t0="$(_k2up_now)"
    K2_UPLOAD_WORKERS_NOW=1
    _k2up_pass 1 "$pick" || return 1
    secs=$(( $(_k2up_now) - t0 ))
    [ "$secs" -gt 0 ] || secs=1
    mbit=$(( picksize * 8 / 1000000 / secs ))
    if [ "$picksize" -lt "$min" ]; then
        K2_UPLOAD_WORKERS_NOW=2
        echo "  no file is large enough to measure the line: 2 at a time."
        return 0
    fi
    [ "$(cat "$sd/$pick.ok")" != 1 ] || K2_UPLOAD_WORKERS_NOW=$(( mbit / 4 ))
    [ "$K2_UPLOAD_WORKERS_NOW" -ge 1 ] || K2_UPLOAD_WORKERS_NOW=1
    [ "$K2_UPLOAD_WORKERS_NOW" -le 6 ] || K2_UPLOAD_WORKERS_NOW=6
    echo "  the line: $((picksize / 1000000)) MB in ${secs} s, about ${mbit} Mbit/s up: ${K2_UPLOAD_WORKERS_NOW} at a time."
}

# _k2up_other_drafts <repo>: the unpublished drafts there are, with how to
# delete each. A note: never fails.
_k2up_other_drafts() {
    local t
    _k2up_gh release list --repo "$1" --limit 50 --json tagName,isDraft --jq '.[] | select(.isDraft) | .tagName' 2>/dev/null | while IFS= read -r t || [ -n "$t" ]; do
        [ -z "$t" ] || echo "  An unpublished draft is left: $t. If that version was given up: gh release delete $t --repo $1 --yes (it keeps the tag)."
    done || true
}

k2_gh_release_upload() {
    local tag="$1" repo="$2" notes="$3"
    shift 3
    local -a flags=() files=()
    while [ "$#" -gt 0 ] && [ "$1" != -- ]; do flags+=("$1"); shift; done
    [ "${1:-}" = -- ] || { echo "FATAL: k2_gh_release_upload: no -- before the files" >&2; return 2; }
    shift
    files=("$@")
    [ "${#files[@]}" -gt 0 ] || { echo "FATAL: k2_gh_release_upload: no files" >&2; return 2; }
    local workers="${K2_RELEASE_UPLOAD_WORKERS:-auto}" tries="${K2_RELEASE_UPLOAD_ATTEMPTS:-3}"
    case "$workers" in [1-8]|auto) ;; *) echo "FATAL: K2_RELEASE_UPLOAD_WORKERS must be 1 to 8, or auto (got $workers)" >&2; return 2 ;; esac
    case "$tries" in [1-5]) ;; *) echo "FATAL: K2_RELEASE_UPLOAD_ATTEMPTS must be 1 to 5 (got $tries)" >&2; return 2 ;; esac
    local f i sd state n left
    for f in "${files[@]}"; do
        [ -f "${f%%#*}" ] || { echo "FATAL: Step 9: ${f%%#*} is not a file" >&2; return 1; }
    done
    sd="$(mktemp -d "${TMPDIR:-/tmp}/k2-upload.XXXXXX")" || return 1
    K2_UPLOAD_SD="$sd"
    printf '%s\n' "${files[@]}" > "$sd/files.txt"
    if ! _k2up_check names "$sd/files.txt" >&2; then
        echo "FATAL: Step 9: the release's files would collide on GitHub (above); nothing was made." >&2
        rm -rf "$sd"; K2_UPLOAD_SD=""
        return 1
    fi

    # 1. The draft: an earlier run's, or a new one (as gh release create
    # makes it before its uploads).
    state="$(_k2up_gh release view "$tag" --repo "$repo" --json isDraft --jq .isDraft 2>"$sd/view.err")" || state=""
    case "$state" in
        true)
            echo "  the draft $tag is there from an earlier run: sending only what is missing or different."
            if ! _k2up_gh release view "$tag" --repo "$repo" --json assets > "$sd/assets.json" 2>"$sd/view.err"; then
                echo "FATAL: Step 9: can't list what the draft $tag holds: $(head -c 300 "$sd/view.err")" >&2
                rm -rf "$sd"; K2_UPLOAD_SD=""
                return 1
            fi
            if ! _k2up_check have "$sd/files.txt" "$sd/assets.json" > "$sd/have.txt"; then
                echo "FATAL: Step 9: the draft $tag holds files that aren't this release's (above); nothing was sent and nothing published." >&2
                echo "  Find out who put them there, take each off with: gh release delete-asset $tag <name> --repo $repo --yes, then run again." >&2
                rm -rf "$sd"; K2_UPLOAD_SD=""
                return 1
            fi
            while read -r n; do [ -z "$n" ] || echo 0 > "$sd/$n.ok"; done < "$sd/have.txt"
            for n in $(_k2up_left); do : > "$sd/$n.there"; done
            echo "  $(grep -c . "$sd/have.txt" || true) of ${#files[@]} files are there already (size and sha256)."
            ;;
        false)
            echo "FATAL: Step 9: $tag is already published; nothing was sent." >&2
            rm -rf "$sd"; K2_UPLOAD_SD=""
            return 1 ;;
        *)
            # Only a clear "not found" makes a draft: GitHub takes two drafts
            # for one tag.
            if ! grep -qi "not found" "$sd/view.err"; then
                echo "FATAL: Step 9: can't tell whether $tag has a draft: $(head -c 300 "$sd/view.err"); nothing was sent. Run it again." >&2
                rm -rf "$sd"; K2_UPLOAD_SD=""
                return 1
            fi
            if ! _k2up_gh release create "$tag" --repo "$repo" --title "$tag" --notes-file "$notes" --draft \
                ${flags[@]+"${flags[@]}"} > "$sd/create.out" 2>&1; then
                cat "$sd/create.out" >&2
                echo "FATAL: Step 9: gh release create $tag --draft failed (above); nothing was uploaded." >&2
                rm -rf "$sd"; K2_UPLOAD_SD=""
                return 1
            fi ;;
    esac
    K2_UPLOAD_DRAFT_TAG="$tag" K2_UPLOAD_DRAFT_REPO="$repo"

    # 2. The files not there yet.
    left="$(_k2up_left)"
    # shellcheck disable=SC2086
    set -- $left
    if [ "$workers" = auto ]; then
        workers=1
        if [ $# -gt 2 ]; then
            K2_UPLOAD_WORKERS_NOW=1
            # A line that can't carry one file alone carries none: stop here.
            if ! _k2up_measure "$@"; then set --; fi
            workers="$K2_UPLOAD_WORKERS_NOW"
            if [ $# -gt 0 ]; then
                left="$(_k2up_left)"
                # shellcheck disable=SC2086
                set -- $left
            fi
        fi
    fi
    if [ $# -gt 0 ]; then
        echo "  uploading $# files to the draft, $workers at a time (largest first, up to $tries tries each)..."
        if ! _k2up_pass "$workers" "$@" && [ "$workers" -gt 1 ]; then
            left="$(_k2up_left)"
            # shellcheck disable=SC2086
            set -- $left
            for n in ${1+"$@"}; do rm -f "$sd/$n.failed"; : > "$sd/$n.there"; done
            echo "  $# files are not up yet: once more, one at a time." >&2
            [ $# = 0 ] || _k2up_pass 1 "$@" || true
        fi
    fi
    local bad=0
    [ -z "$(_k2up_left)" ] || bad=1

    # 3. What the draft holds: these names, uploaded, the sizes and digests.
    if [ "$bad" = 0 ]; then
        if ! _k2up_gh release view "$tag" --repo "$repo" --json assets > "$sd/assets.json" 2>"$sd/view.err"; then
            echo "  ✗ can't list the draft's assets: $(head -c 300 "$sd/view.err")" >&2
            bad=1
        elif ! _k2up_check draft "$sd/files.txt" "$sd/assets.json" >&2; then
            echo "  ✗ the draft's assets don't match the files sent (above)" >&2
            bad=1
        fi
    fi
    if [ "$bad" != 0 ]; then
        echo "FATAL: Step 9: not every file reached the draft release $tag (above). It was not published." >&2
        _k2up_kept "$tag" "$repo" >&2
        K2_UPLOAD_DRAFT_TAG=""
        rm -rf "$sd"; K2_UPLOAD_SD=""
        return 1
    fi

    # 4. Published, with the same flags (as gh release create does last),
    # and this run's title and notes on an earlier run's draft.
    K2_UPLOAD_DRAFT_TAG=""
    if [ "$state" = true ]; then flags+=(--title "$tag" --notes-file "$notes"); fi
    if ! _k2up_gh release edit "$tag" --repo "$repo" --draft=false ${flags[@]+"${flags[@]}"} > "$sd/publish.out" 2>&1; then
        cat "$sd/publish.out" >&2
        echo "FATAL: Step 9: every file is on the draft $tag, but publishing it failed (above): run again (nothing is sent twice), or publish it by hand: gh release edit $tag --repo $repo --draft=false ${flags[*]-}" >&2
        rm -rf "$sd"; K2_UPLOAD_SD=""
        return 1
    fi
    echo "  Released $tag with ${#files[@]} files."
    _k2up_other_drafts "$repo"
    rm -rf "$sd"; K2_UPLOAD_SD=""
}
