#!/usr/bin/env bash
# release-tag-files.sh — how a tag-push workflow puts its files on the
# GitHub release without disturbing the release or changing a file that is
# already there. Called by daemon-binaries.yml and arch-package.yml.
#
#   scripts/release-tag-files.sh wait-published <tag> <minutes> [<commit>]
#   scripts/release-tag-files.sh has-arch-package <tag>
#   scripts/release-tag-files.sh add [--same-bytes] <tag> <file>…
#
# wait-published: release.sh pushes the tag, then fills a draft and
# publishes it only when the draft holds exactly the files it sent. A file
# from anybody else on that draft stops the release, so a workflow waits
# here until the release is published. No release yet, a draft, and a
# GitHub that doesn't answer all mean: keep waiting. Exit 1 after <minutes>.
# With <commit>: exit 1 at once when the tag no longer points at it (a release
# that was started again with other code): this run's files are not that
# release's.
#
# has-arch-package: exit 0 when the published release has its Arch package and
# the package's line in SHA256SUMS-linux-x86_64.txt, so a second run for the
# same tag has nothing to do. Anything else, or no answer: 1.
#
# add: each <file> goes up with <file>.sha256 when that lies beside it.
#   not on the release            upload it
#   there already                 left as it is, whoever made it; its .sha256
#                                 is added when only that is missing and the
#                                 bytes are the same
#   there, and other bytes        left as it is, with a warning; exit 1 with
#                                 --same-bytes
#   its .sig or .sig2 is there,   exit 1: these bytes may not be the signed
#   the file itself is not        ones
#   a broken upload (GitHub       sent again, unless it has a signature
#   lists it, not "uploaded")     (exit 1)
# Nothing is ever replaced but a broken upload and the .sha256 of a file
# that wasn't there.
#
# Environment: K2_RELEASE_REPO (default: lib/release-repo.sh), GH_TOKEN for
# gh, K2_TAG_POLL_SECS (default 30; tests set 0).
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib/release-repo.sh
source "$HERE/lib/release-repo.sh"
# shellcheck source=lib/wait-progress.sh
source "$HERE/lib/wait-progress.sh"
REPO="${K2_RELEASE_REPO:-$K2_RELEASE_REPO_DEFAULT}"

usage() {
    echo "Usage: $0 wait-published <tag> <minutes> [<commit>] | has-arch-package <tag> | add [--same-bytes] <tag> <file>..." >&2
    exit 2
}

sha256_of() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{print $1}'
    else
        shasum -a 256 "$1" | awk '{print $1}'
    fi
}

# A typo would otherwise be waited for, for hours.
release_tag() {
    [[ "$1" =~ ^v[0-9]+\.[0-9]+\.[0-9]+(-rc\.[1-9][0-9]*)?$ ]] || { echo "::error::not a release tag: $1" >&2; exit 2; }
}

cmd_wait_published() {
    [ $# -ge 2 ] && [ $# -le 3 ] && [[ "$2" =~ ^[0-9]+$ ]] || usage
    release_tag "$1"
    local tag="$1" minutes="$((10#$2))" commit="${3:-}" draft deadline err now
    [ -z "$commit" ] || [[ "$commit" =~ ^[0-9a-f]{40}$ ]] || usage
    err="$(mktemp)"
    # shellcheck disable=SC2064
    trap "rm -f '$err'" EXIT
    deadline=$(( $(date +%s) + minutes * 60 ))
    while :; do
        if [ -n "$commit" ]; then
            now="$(gh api "repos/$REPO/commits/$tag" --jq .sha 2>/dev/null)" || now=""
            if [[ "$now" =~ ^[0-9a-f]{40}$ ]] && [ "$now" != "$commit" ]; then
                k2_wait_done
                echo "::error::$tag now points at ${now:0:12}, this run was for ${commit:0:12}: its files are not that release's; nothing was put on it. The tag's newer run does it." >&2
                return 1
            fi
        fi
        draft="$(gh release view "$tag" --repo "$REPO" --json isDraft --jq .isDraft 2>"$err")" || draft=""
        if [ "$draft" = false ]; then
            k2_wait_done
            echo "$tag is published."
            return 0
        fi
        if [ "$(date +%s)" -ge "$deadline" ]; then
            k2_wait_done
            echo "::error::$tag was not published within $minutes min; nothing was put on it. Once it is, re-run the failed jobs of this run." >&2
            if [ -s "$err" ]; then echo "  gh said: $(head -c 300 "$err")" >&2; fi
            return 1
        fi
        k2_wait_tick "waiting for $tag to be published..."
        sleep "${K2_TAG_POLL_SECS:-30}"
    done
}

cmd_has_arch_package() {
    [ $# -eq 1 ] || usage
    release_tag "$1"
    local names name line
    names="$(gh release view "$1" --repo "$REPO" --json isDraft,assets \
        --jq 'select(.isDraft | not) | .assets[] | select((.state // "uploaded") == "uploaded") | .name' 2>/dev/null)" || return 1
    name="$(grep -E "^[a-z0-9]+-${1#v}-x86_64\.pkg\.tar\.zst$" <<<"$names" | head -1)" || true
    [ -n "$name" ] || return 1
    local dir
    dir="$(mktemp -d)"
    gh release download "$1" --repo "$REPO" --pattern SHA256SUMS-linux-x86_64.txt --dir "$dir" >/dev/null 2>&1 || true
    line="$(grep -F "  $name" "$dir/SHA256SUMS-linux-x86_64.txt" 2>/dev/null || true)"
    rm -rf "$dir"
    [ -n "$line" ] || return 1
    echo "$1 has $name and its sums line: nothing to do."
}

# asset <name>: "<state> <sha256 or ->" of a file on the release; empty when
# it isn't there.
asset() { awk -F '\t' -v n="$1" '$1 == n { print $2, $3 }' <<<"$ASSETS"; }

# published_sha <name> <digest or ->: GitHub's own sum, else the download's.
published_sha() {
    if [[ "$2" =~ ^sha256:[0-9a-f]{64}$ ]]; then echo "${2#sha256:}"; return 0; fi
    local dir sum
    dir="$(mktemp -d)"
    gh release download "$TAG" --repo "$REPO" --pattern "$1" --dir "$dir" >&2 && [ -s "$dir/$1" ] \
        || { rm -rf "$dir"; echo "::error::$TAG lists $1 but the download gave no file" >&2; return 1; }
    sum="$(sha256_of "$dir/$1")" || return 1
    rm -rf "$dir"
    echo "$sum"
}

# send <file> <state on the release or empty>
send() {
    if [ -n "$2" ]; then
        gh release upload "$TAG" "$1" --repo "$REPO" --clobber || return 1
    else
        gh release upload "$TAG" "$1" --repo "$REPO" || return 1
    fi
    echo "Uploaded $(basename "$1") to $TAG."
}

add_one() {
    local f="$1" name state digest signed="" s sum have
    name="$(basename "$f")"
    read -r state digest <<<"$(asset "$name")" || true
    for s in sig sig2; do [ -z "$(asset "$name.$s")" ] || signed="$name.$s"; done

    if [ "$state" != uploaded ]; then
        if [ -n "$signed" ]; then
            echo "::error::$TAG has $signed but no complete $name: this build may not be the signed bytes, so nothing was uploaded." >&2
            return 1
        fi
        send "$f" "$state" || return 1
        if [ -f "$f.sha256" ]; then send "$f.sha256" "$(asset "$name.sha256")" || return 1; fi
        return 0
    fi

    have="$(sha256_of "$f")" || return 1
    sum="$(published_sha "$name" "$digest")" || return 1
    if [ "$sum" = "$have" ]; then
        echo "$TAG already has these exact $name bytes${signed:+ (signed)}; left as they are."
        read -r state digest <<<"$(asset "$name.sha256")" || true
        if [ -f "$f.sha256" ] && [ "$state" != uploaded ]; then send "$f.sha256" "$state" || return 1; fi
        return 0
    fi
    if [ "$SAME" = 1 ]; then
        echo "::error::$TAG has a DIFFERENT $name (published $sum, this one $have); a published file is never replaced." >&2
        return 1
    fi
    # add_one runs under "||", so set -e is off in here: every step above
    # returns by itself.
    echo "::warning::$TAG already has $name${signed:+ and its signature}, with other bytes than this build (published $sum, this one $have). The published file stays; this build's was not uploaded."
}

cmd_add() {
    SAME=0
    if [ "${1:-}" = --same-bytes ]; then SAME=1; shift; fi
    [ $# -ge 2 ] || usage
    release_tag "$1"
    TAG="$1"
    shift
    local f bad=0 twice
    for f in "$@"; do
        [ -s "$f" ] || { echo "::error::$f is missing or empty" >&2; exit 1; }
    done
    # A failure here is a failure: without the list nothing is known.
    [ "$(gh release view "$TAG" --repo "$REPO" --json isDraft --jq .isDraft)" = false ] \
        || { echo "::error::$TAG is not published: nothing was put on it." >&2; exit 1; }
    ASSETS="$(gh release view "$TAG" --repo "$REPO" --json assets \
        --jq '.assets[] | [.name, (.state // "uploaded"), (if (.digest // "") == "" then "-" else .digest end)] | @tsv')"
    twice="$(cut -f1 <<<"$ASSETS" | sort | uniq -d | head -1)"
    if [ -n "$twice" ] || [ "$(grep -c . <<<"$ASSETS")" -ge 100 ]; then
        echo "::error::$TAG's list of files can't be relied on (${twice:-100 files or more}${twice:+ is on it twice}): nothing was uploaded." >&2
        exit 1
    fi
    for f in "$@"; do add_one "$f" || bad=1; done
    return "$bad"
}

case "${1:-}" in
    wait-published) shift; cmd_wait_published "$@" ;;
    has-arch-package) shift; cmd_has_arch_package "$@" ;;
    add) shift; cmd_add "$@" ;;
    *) usage ;;
esac
