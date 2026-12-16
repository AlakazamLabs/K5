#!/bin/bash
# Dry test for release.sh's k2-ptyd checks (prd-k2-ptyd-v1 P2/P59):
# k2_daemon_helper_verify_tarball_ptyd passes on an update bundle that
# carries an executable nested k2-ptyd and fails loudly on one without it
# (or with it not executable), and release.sh calls both checks. Runs
# anywhere (codesign and spctl are stubs; no notarytool needed).
set -euo pipefail
here="$(cd "$(dirname "$0")/../.." && pwd)"
# shellcheck source=../../scripts/macos-daemon-helper-app.sh
. "$here/scripts/macos-daemon-helper-app.sh"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
. "$here/tests/packaging/_shasum.sh"; need_shasum "$work"
mac="$work/ok/K2.app/Contents/Helpers/$K2_DAEMON_HELPER_APP/Contents/MacOS"
mkdir -p "$mac"
printf 'x' > "$mac/k2-daemon"; printf 'x' > "$mac/$K2_DAEMON_HELPER_PTYD"
chmod 0755 "$mac/k2-daemon" "$mac/$K2_DAEMON_HELPER_PTYD"
tar -czf "$work/ok.tar.gz" -C "$work/ok" K2.app
k2_daemon_helper_verify_tarball_ptyd "$work/ok.tar.gz" >/dev/null || { echo "FAIL: a good bundle was refused"; exit 1; }

chmod 0644 "$mac/$K2_DAEMON_HELPER_PTYD"
tar -czf "$work/noexec.tar.gz" -C "$work/ok" K2.app
if k2_daemon_helper_verify_tarball_ptyd "$work/noexec.tar.gz" 2>/dev/null; then echo "FAIL: a non-executable k2-ptyd passed"; exit 1; fi

rm "$mac/$K2_DAEMON_HELPER_PTYD"
tar -czf "$work/missing.tar.gz" -C "$work/ok" K2.app
if k2_daemon_helper_verify_tarball_ptyd "$work/missing.tar.gz" 2>/dev/null; then echo "FAIL: a bundle without k2-ptyd passed"; exit 1; fi

# The export worker (vs-live §3.1): the same check on the update bundle.
printf 'x' > "$mac/$K2_DAEMON_HELPER_EXPORT"; chmod 0755 "$mac/$K2_DAEMON_HELPER_EXPORT"
tar -czf "$work/export.tar.gz" -C "$work/ok" K2.app
k2_daemon_helper_verify_tarball_export "$work/export.tar.gz" >/dev/null || { echo "FAIL: a bundle with k2-export was refused"; exit 1; }
chmod 0644 "$mac/$K2_DAEMON_HELPER_EXPORT"
tar -czf "$work/export-noexec.tar.gz" -C "$work/ok" K2.app
if k2_daemon_helper_verify_tarball_export "$work/export-noexec.tar.gz" 2>/dev/null; then echo "FAIL: a non-executable k2-export passed"; exit 1; fi
rm "$mac/$K2_DAEMON_HELPER_EXPORT"
tar -czf "$work/export-missing.tar.gz" -C "$work/ok" K2.app
if k2_daemon_helper_verify_tarball_export "$work/export-missing.tar.gz" 2>/dev/null; then echo "FAIL: a bundle without k2-export passed"; exit 1; fi

# The .pptx slide renderer: the same check on the update bundle.
printf 'x' > "$mac/$K2_DAEMON_HELPER_DECKRENDER"; chmod 0755 "$mac/$K2_DAEMON_HELPER_DECKRENDER"
tar -czf "$work/deckrender.tar.gz" -C "$work/ok" K2.app
k2_daemon_helper_verify_tarball_deckrender "$work/deckrender.tar.gz" >/dev/null || { echo "FAIL: a bundle with k2-deckrender was refused"; exit 1; }
chmod 0644 "$mac/$K2_DAEMON_HELPER_DECKRENDER"
tar -czf "$work/deckrender-noexec.tar.gz" -C "$work/ok" K2.app
if k2_daemon_helper_verify_tarball_deckrender "$work/deckrender-noexec.tar.gz" 2>/dev/null; then echo "FAIL: a non-executable k2-deckrender passed"; exit 1; fi
rm "$mac/$K2_DAEMON_HELPER_DECKRENDER"
tar -czf "$work/deckrender-missing.tar.gz" -C "$work/ok" K2.app
if k2_daemon_helper_verify_tarball_deckrender "$work/deckrender-missing.tar.gz" 2>/dev/null; then echo "FAIL: a bundle without k2-deckrender passed"; exit 1; fi

# The 3D stills renderer: the same check on the update bundle.
printf 'x' > "$mac/$K2_DAEMON_HELPER_SCENERENDER"; chmod 0755 "$mac/$K2_DAEMON_HELPER_SCENERENDER"
tar -czf "$work/scenerender.tar.gz" -C "$work/ok" K2.app
k2_daemon_helper_verify_tarball_scenerender "$work/scenerender.tar.gz" >/dev/null || { echo "FAIL: a bundle with k2-scenerender was refused"; exit 1; }
chmod 0644 "$mac/$K2_DAEMON_HELPER_SCENERENDER"
tar -czf "$work/scenerender-noexec.tar.gz" -C "$work/ok" K2.app
if k2_daemon_helper_verify_tarball_scenerender "$work/scenerender-noexec.tar.gz" 2>/dev/null; then echo "FAIL: a non-executable k2-scenerender passed"; exit 1; fi
rm "$mac/$K2_DAEMON_HELPER_SCENERENDER"
tar -czf "$work/scenerender-missing.tar.gz" -C "$work/ok" K2.app
if k2_daemon_helper_verify_tarball_scenerender "$work/scenerender-missing.tar.gz" 2>/dev/null; then echo "FAIL: a bundle without k2-scenerender passed"; exit 1; fi

# The agent pane: the same check on the update bundle.
printf 'x' > "$mac/$K2_DAEMON_HELPER_PANE"; chmod 0755 "$mac/$K2_DAEMON_HELPER_PANE"
tar -czf "$work/pane.tar.gz" -C "$work/ok" K2.app
k2_daemon_helper_verify_tarball_pane "$work/pane.tar.gz" >/dev/null || { echo "FAIL: a bundle with the agent pane was refused"; exit 1; }
chmod 0644 "$mac/$K2_DAEMON_HELPER_PANE"
tar -czf "$work/pane-noexec.tar.gz" -C "$work/ok" K2.app
if k2_daemon_helper_verify_tarball_pane "$work/pane-noexec.tar.gz" 2>/dev/null; then echo "FAIL: a non-executable agent pane passed"; exit 1; fi
rm "$mac/$K2_DAEMON_HELPER_PANE"
tar -czf "$work/pane-missing.tar.gz" -C "$work/ok" K2.app
if k2_daemon_helper_verify_tarball_pane "$work/pane-missing.tar.gz" 2>/dev/null; then echo "FAIL: a bundle without the agent pane passed"; exit 1; fi
# Under the brand's app name (K5.app, a partner's), never a hard-coded K2.app.
k5mac="$work/k5/K5.app/Contents/Helpers/$K2_DAEMON_HELPER_APP/Contents/MacOS"
mkdir -p "$k5mac"; printf 'x' > "$k5mac/$K2_DAEMON_HELPER_PANE"; chmod 0755 "$k5mac/$K2_DAEMON_HELPER_PANE"
tar -czf "$work/k5-pane.tar.gz" -C "$work/k5" K5.app
K2_MAC_APP_NAME=K5.app k2_daemon_helper_verify_tarball_pane "$work/k5-pane.tar.gz" >/dev/null \
    || { echo "FAIL: a K5.app bundle with the agent pane was refused (K2_MAC_APP_NAME=K5.app)"; exit 1; }
printf 'x' > "$mac/$K2_DAEMON_HELPER_PANE"; chmod 0755 "$mac/$K2_DAEMON_HELPER_PANE"
tar -czf "$work/k2-pane-as-k5.tar.gz" -C "$work/ok" K2.app
if K2_MAC_APP_NAME=K5.app k2_daemon_helper_verify_tarball_pane "$work/k2-pane-as-k5.tar.gz" 2>/dev/null; then echo "FAIL: a K2.app bundle passed as K5.app's"; exit 1; fi
rm "$mac/$K2_DAEMON_HELPER_PANE"

# The k5 command's program, with a stub codesign: the same signature
# check (k2_k5_cli_check_signature) after Step 3 (k2_k5_cli_verify_signed),
# after notarization (k2_k5_cli_verify_shipped) and in the update bundle
# (k2_k5_cli_verify_tarball): its own identifier, never the daemon's, a
# strict verify, the hardened runtime, the daemon's Team ID and no
# entitlements. verify_signed also runs its --version (cli/k2's), and the
# bundle must carry it at Contents/MacOS/k5-cli, executable.
(
    k5w="$work/k5sig"; mkdir -p "$k5w/stub" "$k5w/cli" "$k5w/K2.app/Contents/MacOS" "$k5w/K2.app/Contents/Helpers/$K2_DAEMON_HELPER_APP/Contents/MacOS"
    printf '#!/bin/bash\nK2_CLI_VERSION="9.8.7"\n' > "$k5w/cli/k2"
    printf '#!/bin/sh\necho "k2 ${STUB_K5_SAYS:-9.8.7}"\n' > "$k5w/K2.app/Contents/MacOS/k5-cli"
    printf 'x' > "$k5w/K2.app/Contents/Helpers/$K2_DAEMON_HELPER_APP/Contents/MacOS/k2-daemon"
    chmod 0755 "$k5w/K2.app/Contents/MacOS/k5-cli"
    # It logs each k5-cli path it is asked about, so a test can see where
    # the tarball check looked.
    cat > "$k5w/stub/codesign" <<'EOF'
#!/bin/bash
for a in "$@"; do last="$a"; done
case "$last" in *k5-cli) [ -z "${STUB_K5_LOG:-}" ] || printf '%s %s\n' "$1" "$last" >>"$STUB_K5_LOG" ;; esac
case "$1" in
    --verify) case "$last" in
                  *k5-cli) [ -z "${STUB_K5_UNSIGNED:-}" ] || { echo "$last: code object is not signed at all" >&2; exit 1; } ;;
              esac; exit 0 ;;
    -dv) case "$2" in
             *k5-cli) [ -z "${STUB_K5_UNSIGNED:-}" ] || { echo "$2: code object is not signed at all" >&2; exit 1; }
                      echo "Identifier=${STUB_K5_ID:-dev.k2.app.k5-cli}" >&2
                      echo "CodeDirectory v=20500 size=1 flags=${STUB_K5_FLAGS:-0x10000(runtime)} hashes=1" >&2
                      echo "TeamIdentifier=${STUB_K5_TEAM:-TEAM}" >&2 ;;
             *) echo "Identifier=dev.k2.app.daemon" >&2; echo "TeamIdentifier=TEAM" >&2 ;;
         esac; exit 0 ;;
    -d) [ -z "${STUB_K5_ENTS:-}" ] || printf '%s\n' "$STUB_K5_ENTS"; exit 0 ;;
esac
exit 1
EOF
    printf '#!/bin/sh\nexit 0\n' > "$k5w/stub/spctl"
    chmod +x "$k5w/stub/codesign" "$k5w/stub/spctl"
    cd "$k5w"
    export PATH="$k5w/stub:$PATH"
    tar -czf "$work/k5.tar.gz" -C "$k5w" K2.app
    k2_k5_cli_verify_signed "$k5w/K2.app" >/dev/null || { echo "FAIL: a well-signed k5-cli was refused"; exit 1; }
    k2_k5_cli_verify_shipped "$k5w/K2.app" >/dev/null || { echo "FAIL: a well-signed notarized k5-cli was refused"; exit 1; }
    export STUB_K5_LOG="$work/k5-codesign.log"
    tmp_before="$(ls -A "${TMPDIR:-/tmp}" | grep -c '^k2-k5-tarball\.' || true)"
    k2_k5_cli_verify_tarball "$work/k5.tar.gz" >/dev/null || { echo "FAIL: a bundle with a well-signed k5-cli was refused"; exit 1; }
    # It checked the k5-cli it unpacked, not the one in the tree it was
    # packed from, and left no folder behind.
    grep -q -- "^--verify .*/k2-k5-tarball\.[^/]*/K2\.app/Contents/MacOS/k5-cli\$" "$STUB_K5_LOG" \
        || { echo "FAIL: the tarball check did not verify the unpacked k5-cli: $(cat "$STUB_K5_LOG")"; exit 1; }
    if grep -qF -- "$k5w/K2.app" "$STUB_K5_LOG"; then echo "FAIL: the tarball check looked at the packed tree, not the bundle"; exit 1; fi
    tmp_after="$(ls -A "${TMPDIR:-/tmp}" | grep -c '^k2-k5-tarball\.' || true)"
    [ "$tmp_after" = "$tmp_before" ] || { echo "FAIL: the tarball check left its unpack folder behind"; exit 1; }
    unset STUB_K5_LOG
    for bad in "STUB_K5_ID=dev.k2.app.daemon" "STUB_K5_ID=k5-cli" "STUB_K5_UNSIGNED=1" "STUB_K5_FLAGS=0x0(none)" "STUB_K5_TEAM=OTHER" \
               "STUB_K5_ENTS=<dict><key>keychain-access-groups</key></dict>"; do
        for step in k2_k5_cli_verify_signed k2_k5_cli_verify_shipped; do
            if env "$bad" bash -c '. "$1/scripts/macos-daemon-helper-app.sh"; '"$step"' "$2"' _ "$here" "$k5w/K2.app" >/dev/null 2>&1; then
                echo "FAIL: $step passed with $bad"; exit 1
            fi
        done
        if env "$bad" bash -c '. "$1/scripts/macos-daemon-helper-app.sh"; k2_k5_cli_verify_tarball "$2"' _ "$here" "$work/k5.tar.gz" >/dev/null 2>&1; then
            echo "FAIL: k2_k5_cli_verify_tarball passed with $bad"; exit 1
        fi
    done
    tmp_after="$(ls -A "${TMPDIR:-/tmp}" | grep -c '^k2-k5-tarball\.' || true)"
    [ "$tmp_after" = "$tmp_before" ] || { echo "FAIL: a refused tarball check left its unpack folder behind"; exit 1; }
    if STUB_K5_SAYS=1.2.3 k2_k5_cli_verify_signed "$k5w/K2.app" >/dev/null 2>&1; then
        echo "FAIL: k2_k5_cli_verify_signed passed with STUB_K5_SAYS=1.2.3"; exit 1
    fi
    k5="$k5w/K2.app/Contents/MacOS/$K2_K5_CLI_EXE"
    chmod 0644 "$k5"
    tar -czf "$work/k5-noexec.tar.gz" -C "$k5w" K2.app
    if k2_k5_cli_verify_tarball "$work/k5-noexec.tar.gz" 2>/dev/null; then echo "FAIL: a non-executable k5-cli passed"; exit 1; fi
    rm "$k5"
    tar -czf "$work/k5-missing.tar.gz" -C "$k5w" K2.app
    if k2_k5_cli_verify_tarball "$work/k5-missing.tar.gz" 2>/dev/null; then echo "FAIL: a bundle without k5-cli passed"; exit 1; fi
)
grep -q '^k2_k5_cli_verify_shipped "$K2RN_APP" || exit 1$' "$here/scripts/release.sh" || { echo "FAIL: release.sh doesn't check the notarized app's k5-cli"; exit 1; }
grep -q '^k2_k5_cli_verify_tarball "target/release/bundle/macos/${K2RN_APP_TARBALL}" || exit 1$' "$here/scripts/release.sh" || { echo "FAIL: release.sh doesn't check the update bundle's k5-cli"; exit 1; }

# ── The standalone macOS daemon embeds the signed k2-ptyd, k2-export and agent pane ──
# Stubs on PATH: `codesign` accepts the nested k2-ptyd as dev.k2.app.ptyd,
# k2-export as dev.k2.app.export and the pane as dev.k2.app.pane (or refuses
# with STUB_BAD_SIG=1) and accepts ad-hoc re-signing (`codesign -s -
# --force`); `cargo` builds a stub host `k2-embed-pack`
# (tests/release/fixtures/stub-k2-embed-pack.sh: default macho mode, never
# recompiling k2-daemon, K2_EMBED_V2 with the pane as k5-agent); any other
# cargo call (a k2-daemon rebuild: there is no cargo embed on macOS) fails
# loudly.
stub="$work/stub"; mkdir -p "$stub" "$work/proj/scripts/k2sign" "$work/proj/scripts/lib" "$work/proj/tests/release" "$work/proj/crates/k2-daemon" "$work/proj/target/release"
cp "$here/scripts/linux-ptyd-embed.sh" "$work/proj/scripts/"
cat > "$work/proj/target/release/k2-daemon" <<'EOF'
#!/bin/sh
# stale-target-daemon-bytes
[ -n "${STUB_EXEC_LOG:-}" ] && printf '%s\n' "$*" >> "$STUB_EXEC_LOG"
if [ "${STUB_DAEMON_RC:-0}" -eq 77 ]; then
    echo "[k5-switch] this computer runs K5 now"
    exit 77
fi
exit "${STUB_DAEMON_RC:-0}"
EOF
chmod 0755 "$work/proj/target/release/k2-daemon"
# The standalone build's own checks read these in the project it builds:
# k2sign.py's finder and check-daemon-asset.py's payload reader, each with
# the stub daemons' section seam (fixtures/stub_section.py: a shell-script
# daemon's payload after its lines; a Mach-O's by the real reader).
for f in scripts/k2sign/k2sign.py scripts/lib/check-daemon-asset.py; do
    python3 -I "$here/tests/release/fixtures/helper_daemon.py" seam "$here/$f" "$work/proj/$f"
done
cp "$here/tests/release/own-daemon-checkers.sh" "$work/proj/tests/release/"
printf '[package]\nname = "k2-daemon"\nversion = "9.9.9"\n' > "$work/proj/crates/k2-daemon/Cargo.toml"
export STUB_FIX="$here/tests/release/fixtures"
HD="$STUB_FIX/helper_daemon.py"
cat > "$stub/codesign" <<'EOF'
#!/bin/bash
[ "${STUB_BAD_SIG:-0}" = 1 ] && { echo "invalid signature" >&2; exit 1; }
case "$1" in
    --verify) exit 0 ;;
    -s) [ -n "${STUB_RESIGN_LOG:-}" ] && echo "$*" >> "$STUB_RESIGN_LOG"; exit 0 ;;
    -dv) case "$2" in *k2-export) echo "Identifier=dev.k2.app.export" >&2 ;; *k2-agent) echo "Identifier=dev.k2.app.pane" >&2 ;; *) echo "Identifier=dev.k2.app.ptyd" >&2 ;; esac; echo "TeamIdentifier=TEAM" >&2; exit 0 ;;
esac
exit 1
EOF
cat > "$stub/cargo" <<'EOF'
#!/bin/bash
set -euo pipefail
[ -n "${STUB_CARGO_LOG:-}" ] && echo "$*" >> "$STUB_CARGO_LOG"
case " $* " in
    *" -p k2-embed --bin k2-embed-pack "*)
        pdir="${CARGO_TARGET_DIR:-target}/release"
        mkdir -p "$pdir"
        printf '#!/bin/bash\nexec bash "$STUB_FIX/stub-k2-embed-pack.sh" "$@"\n' > "$pdir/k2-embed-pack"
        chmod +x "$pdir/k2-embed-pack"
        exit 0
        ;;
esac
echo "stub cargo: unexpected cargo call ($*): the standalone macOS daemon is packed, never rebuilt" >&2
exit 1
EOF
chmod +x "$stub/codesign" "$stub/cargo"
app="$work/app/K2.app"
pdir="$app/Contents/Helpers/$K2_DAEMON_HELPER_APP/Contents/MacOS"
mkdir -p "$pdir"
cat > "$pdir/k2-daemon" <<'EOF'
#!/bin/sh
# nested-daemon-bytes
[ -n "${STUB_EXEC_LOG:-}" ] && printf '%s\n' "$*" >> "$STUB_EXEC_LOG"
if [ "${STUB_DAEMON_RC:-0}" -eq 77 ]; then
    echo "[k5-switch] this computer runs K5 now"
    exit 77
fi
exit "${STUB_DAEMON_RC:-0}"
EOF
chmod 0755 "$pdir/k2-daemon"
# nest <name> <file name> [macho flag]: a nested helper shaped like the shipped one.
nest() { python3 -I "$HD" macho "$pdir/$2" "$1" ${3:+"$3"}; chmod 0755 "$pdir/$2"; }
nest ptyd "$K2_DAEMON_HELPER_PTYD"
sha="$(shasum -a 256 "$pdir/$K2_DAEMON_HELPER_PTYD" | cut -d' ' -f1)"
nest export "$K2_DAEMON_HELPER_EXPORT"
esha="$(shasum -a 256 "$pdir/$K2_DAEMON_HELPER_EXPORT" | cut -d' ' -f1)"
nest pane "$K2_DAEMON_HELPER_PANE"
nsha="$(shasum -a 256 "$pdir/$K2_DAEMON_HELPER_PANE" | cut -d' ' -f1)"
standalone() { CARGO_TARGET_DIR="$work/proj/target" PATH="$stub:$PATH" k2_build_standalone_macos_daemon "$app" "$work/standalone" "$work/proj"; }
# When BOTH a stale target/release/k2-daemon and a fresh APP helper exe exist,
# _k2_standalone_base_daemon MUST pick APP's nested k2-daemon first.
picked_base="$(CARGO_TARGET_DIR="$work/proj/target" _k2_standalone_base_daemon "$app" "$work/proj")"
[ "$picked_base" = "$pdir/k2-daemon" ] \
    || { echo "FAIL: _k2_standalone_base_daemon picked '$picked_base', expected APP helper '$pdir/k2-daemon'"; exit 1; }
: > "$work/cargo.log"
: > "$work/resign.log"
: > "$work/exec.log"
STUB_CARGO_LOG="$work/cargo.log" STUB_RESIGN_LOG="$work/resign.log" STUB_EXEC_LOG="$work/exec.log" \
    CARGO_TARGET_DIR="$work/proj/target" PATH="$stub:$PATH" \
    k2_build_standalone_macos_daemon "$app" "$work/standalone" "$work/proj" > "$work/pack.log" 2>&1 \
    || { echo "FAIL: the standalone pack with a signed k2-ptyd, k2-export and agent pane was refused:"; cat "$work/pack.log"; exit 1; }
grep -q "packs exactly k2-export, k2-ptyd, k5-agent (K2_EMBED_V2)" "$work/pack.log" \
    && grep -q "own-daemon-checkers: macos .* 2 checkers passed" "$work/pack.log" \
    && grep -q "__K2EMBED payload, the set pinned" "$work/pack.log" \
    || { echo "FAIL: the pack did not check its K2_EMBED_V2 set and run both checkers: $(cat "$work/pack.log")"; exit 1; }
grep -q "nested-daemon-bytes" "$work/standalone" \
    || { echo "FAIL: standalone daemon did not pack APP's nested k2-daemon"; exit 1; }
if grep -q "stale-target-daemon-bytes" "$work/standalone"; then
    echo "FAIL: standalone daemon packed stale target/release/k2-daemon instead of APP's nested k2-daemon"; exit 1
fi
grep -q "$sha" "$work/standalone" || { echo "FAIL: the standalone daemon does not carry the signed k2-ptyd's sha256"; exit 1; }
grep -q "$esha" "$work/standalone" || { echo "FAIL: the standalone daemon does not carry the signed k2-export's sha256"; exit 1; }
if grep -q -- "-p k2-daemon" "$work/cargo.log"; then
    echo "FAIL: default macho mode unexpectedly recompiled k2-daemon: $(cat "$work/cargo.log")"; exit 1
fi
grep -q -- "^-s - --force --identifier ${K2_DAEMON_HELPER_EXE} " "$work/resign.log" \
    || { echo "FAIL: default macho mode did not pass --identifier ${K2_DAEMON_HELPER_EXE} to ad-hoc codesign: $(cat "$work/resign.log")"; exit 1; }
if grep -q -- "--identifier [^ ]*\.pack\.[^ ]*\.tmp" "$work/resign.log"; then
    echo "FAIL: ad-hoc codesign used a .pack.<PID>.tmp identifier: $(cat "$work/resign.log")"; exit 1
fi
grep -qx -- "--version" "$work/exec.log" \
    || { echo "FAIL: native-arch standalone pack did not smoke-exec --version: $(cat "$work/exec.log")"; exit 1; }
grep -q "$nsha" "$work/standalone" || { echo "FAIL: the standalone daemon does not carry the signed agent pane's sha256"; exit 1; }
rm -f "$work/standalone"
# Without the pane (_k2_standalone_pack's V1 form): the two-helper payload,
# which this tree's own checkers refuse, unpublished.
if v1_out="$(CARGO_TARGET_DIR="$work/proj/target" PATH="$stub:$PATH" \
    _k2_standalone_pack "$pdir/k2-daemon" "$pdir/$K2_DAEMON_HELPER_PTYD" "$pdir/$K2_DAEMON_HELPER_EXPORT" "$work/standalone-v1" "$work/proj" 2>&1)"; then
    echo "FAIL: a pane-less (K2_EMBED_V1) standalone daemon passed: $v1_out"; exit 1
fi
grep -q "packs exactly k2-export, k2-ptyd (K2_EMBED_V1)" <<<"$v1_out" && grep -q "has no k5-agent" <<<"$v1_out" && [ ! -e "$work/standalone-v1" ] \
    || { echo "FAIL: the K2_EMBED_V1 pack was not refused for its missing pane: $v1_out"; exit 1; }
# A Mach-O base (cross-arch: no exec smoke), read by the real readers with no
# seam: the packed daemon passes this tree's own-daemon-checkers.sh.
cp "$pdir/k2-daemon" "$work/nested-shell.keep"
python3 -I "$HD" macho-daemon "$pdir/k2-daemon" nested-daemon-bytes
cross_target="x86_64-apple-darwin"
[ "$(uname -m)" = x86_64 ] && cross_target="aarch64-apple-darwin"
K2_MAC_TARGET="$cross_target" CARGO_TARGET_DIR="$work/proj/target" PATH="$stub:$PATH" \
    k2_build_standalone_macos_daemon "$app" "$work/standalone-macho" "$work/proj" > "$work/pack-macho.log" 2>&1 \
    || { echo "FAIL: the Mach-O standalone pack was refused:"; cat "$work/pack-macho.log"; exit 1; }
real_out="$(bash "$here/tests/release/own-daemon-checkers.sh" macos "$work/standalone-macho" 9.9.9 2>&1)" \
    && [[ "$real_out" == *"__K2EMBED payload, the set pinned"* ]] \
    || { echo "FAIL: the real checkers refuse the packed Mach-O daemon: $real_out"; exit 1; }
cp "$work/nested-shell.keep" "$pdir/k2-daemon"
rm -f "$work/standalone-macho"
# Native-arch exec smoke: exit 77 with [k5-switch] passes; exit 137 (AMFI) and exit 1 fail loudly without publishing.
STUB_DAEMON_RC=77 CARGO_TARGET_DIR="$work/proj/target" PATH="$stub:$PATH" \
    k2_build_standalone_macos_daemon "$app" "$work/standalone-k5sw" "$work/proj" >/dev/null \
    || { echo "FAIL: native-arch smoke-exec refused valid exit 77 [k5-switch] daemon"; exit 1; }
rm -f "$work/standalone-k5sw"
for bad_rc in 137 1; do
    if STUB_DAEMON_RC="$bad_rc" CARGO_TARGET_DIR="$work/proj/target" PATH="$stub:$PATH" \
        k2_build_standalone_macos_daemon "$app" "$work/standalone-bad-exec" "$work/proj" >/dev/null 2>&1; then
        echo "FAIL: native-arch smoke-exec passed with daemon rc=$bad_rc"; exit 1
    fi
    [ ! -e "$work/standalone-bad-exec" ] || { echo "FAIL: daemon with rc=$bad_rc was published"; exit 1; }
done
# Cross-arch pack skips native --version smoke-exec cleanly (even if stub daemon would return 137).
cross_target="x86_64-apple-darwin"
[ "$(uname -m)" = x86_64 ] && cross_target="aarch64-apple-darwin"
: > "$work/exec.log"
STUB_DAEMON_RC=137 STUB_EXEC_LOG="$work/exec.log" K2_MAC_TARGET="$cross_target" \
    CARGO_TARGET_DIR="$work/proj/target" PATH="$stub:$PATH" \
    k2_build_standalone_macos_daemon "$app" "$work/standalone-cross" "$work/proj" >/dev/null \
    || { echo "FAIL: cross-arch standalone pack failed"; exit 1; }
[ ! -s "$work/exec.log" ] \
    || { echo "FAIL: cross-arch standalone pack unexpectedly executed target binary: $(cat "$work/exec.log")"; exit 1; }
rm -f "$work/standalone-cross"
# Fallback when APP's nested k2-daemon is absent: falls back to target/release/k2-daemon.
mv "$pdir/k2-daemon" "$work/nested-daemon.keep"
fallback_base="$(CARGO_TARGET_DIR="$work/proj/target" _k2_standalone_base_daemon "$app" "$work/proj")"
[ "$fallback_base" = "$work/proj/target/release/k2-daemon" ] \
    || { echo "FAIL: fallback base daemon picked '$fallback_base', expected '$work/proj/target/release/k2-daemon'"; exit 1; }
mv "$work/nested-daemon.keep" "$pdir/k2-daemon"
# Compute-Intel path: target/x86_64-apple-darwin/release/k2-daemon absent;
# packs directly from APP's nested k2-daemon with zero Intel cargo compile.
: > "$work/cargo.log"
STUB_CARGO_LOG="$work/cargo.log" K2_MAC_TARGET="x86_64-apple-darwin" CARGO_TARGET_DIR="$work/proj/target" PATH="$stub:$PATH" \
    k2_build_standalone_macos_daemon "$app" "$work/standalone-x64" "$work/proj" >/dev/null \
    || { echo "FAIL: compute-Intel fallback from APP nested k2-daemon failed"; exit 1; }
grep -q "nested-daemon-bytes" "$work/standalone-x64" && grep -q "$sha" "$work/standalone-x64" && grep -q "$esha" "$work/standalone-x64" \
    || { echo "FAIL: compute-Intel standalone daemon did not pack APP's nested k2-daemon"; exit 1; }
if grep -q -- "x86_64-apple-darwin" "$work/cargo.log"; then
    echo "FAIL: compute-Intel standalone pack cross-compiled for x86_64: $(cat "$work/cargo.log")"; exit 1
fi
rm -f "$work/standalone-x64"
if STUB_NO_EMBED=1 CARGO_TARGET_DIR="$work/proj/target" PATH="$stub:$PATH" k2_build_standalone_macos_daemon "$app" "$work/standalone" "$work/proj" >/dev/null 2>&1; then
    echo "FAIL: a standalone daemon without the embed passed"; exit 1
fi
[ ! -e "$work/standalone" ] || { echo "FAIL: a daemon without the embed was published"; exit 1; }
if STUB_NO_EXPORT_EMBED=1 CARGO_TARGET_DIR="$work/proj/target" PATH="$stub:$PATH" k2_build_standalone_macos_daemon "$app" "$work/standalone" "$work/proj" >/dev/null 2>&1; then
    echo "FAIL: a standalone daemon without the k2-export embed passed"; exit 1
fi
[ ! -e "$work/standalone" ] || { echo "FAIL: a daemon without the k2-export embed was published"; exit 1; }
if STUB_NO_PANE_EMBED=1 CARGO_TARGET_DIR="$work/proj/target" PATH="$stub:$PATH" k2_build_standalone_macos_daemon "$app" "$work/standalone" "$work/proj" >/dev/null 2>&1; then
    echo "FAIL: a standalone daemon without the agent pane embed passed"; exit 1
fi
[ ! -e "$work/standalone" ] || { echo "FAIL: a daemon without the agent pane embed was published"; exit 1; }
if STUB_BAD_SIG=1 CARGO_TARGET_DIR="$work/proj/target" PATH="$stub:$PATH" k2_build_standalone_macos_daemon "$app" "$work/standalone" "$work/proj" >/dev/null 2>&1; then
    echo "FAIL: an unsigned k2-ptyd was embedded"; exit 1
fi
# The cargo embed mode is refused by name, naming the fix, in the
# foreground build, the background start and the header-pad check, with no
# cargo call and nothing published (one scheme on macOS: __K2EMBED).
cargo_gone="K2_STANDALONE_EMBED_MODE=cargo is gone: the macOS daemon carries its helpers in __K2EMBED only; use the default macho mode"
for call in "k2_build_standalone_macos_daemon $app $work/standalone-cargo $work/proj" \
    "k2_standalone_macos_daemon_start $app $work/stage-cargo $work/proj" \
    "k2_standalone_check_header_pad $pdir/k2-daemon $work/proj"; do
    : > "$work/cargo.log"
    if cg_out="$(STUB_CARGO_LOG="$work/cargo.log" K2_STANDALONE_EMBED_MODE=cargo CARGO_TARGET_DIR="$work/proj/target" PATH="$stub:$PATH" $call 2>&1)"; then
        echo "FAIL: K2_STANDALONE_EMBED_MODE=cargo was accepted by ${call%% *}: $cg_out"; exit 1
    fi
    grep -qF "$cargo_gone" <<<"$cg_out" && [ ! -s "$work/cargo.log" ] && [ ! -e "$work/standalone-cargo" ] && [ ! -e "$work/stage-cargo/build.log" ] \
        || { echo "FAIL: ${call%% *} under K2_STANDALONE_EMBED_MODE=cargo did not refuse with the fix named (or ran cargo / published): $cg_out / $(cat "$work/cargo.log")"; exit 1; }
done
if um_out="$(K2_STANDALONE_EMBED_MODE=fast CARGO_TARGET_DIR="$work/proj/target" PATH="$stub:$PATH" \
    k2_build_standalone_macos_daemon "$app" "$work/standalone-cargo" "$work/proj" 2>&1)"; then
    echo "FAIL: an unknown K2_STANDALONE_EMBED_MODE was accepted"; exit 1
fi
grep -q "unknown K2_STANDALONE_EMBED_MODE='fast': the macOS daemon carries its helpers in __K2EMBED only; use the default macho mode" <<<"$um_out" \
    || { echo "FAIL: an unknown mode was not refused with the fix named: $um_out"; exit 1; }

# ── header padding: early check, and no fallback ──
# (a) k2_standalone_check_header_pad passes when padded and fails loudly when
# unpadded or malformed (cargo mode is refused above).
chk_out="$(CARGO_TARGET_DIR="$work/proj/target" PATH="$stub:$PATH" \
    k2_standalone_check_header_pad "$pdir/k2-daemon" "$work/proj" 2>&1)" \
    || { echo "FAIL: k2_standalone_check_header_pad refused padded daemon: $chk_out"; exit 1; }
grep -q "k2-embed-pack: header-pad ok " <<<"$chk_out" \
    || { echo "FAIL: unexpected header-pad ok output: $chk_out"; exit 1; }

chk_fail_out=""
if chk_fail_out="$(STUB_HEADER_PAD_FAIL=1 CARGO_TARGET_DIR="$work/proj/target" PATH="$stub:$PATH" \
    k2_standalone_check_header_pad "$pdir/k2-daemon" "$work/proj" 2>&1)"; then
    echo "FAIL: k2_standalone_check_header_pad passed on unpadded daemon"; exit 1
fi
grep -q "failed Mach-O header-pad check (exit 65)" <<<"$chk_fail_out" \
    && grep -q -- "-Wl,-headerpad,400" <<<"$chk_fail_out" \
    && grep -q "the macOS daemon carries its helpers in __K2EMBED only, so there is no fallback" <<<"$chk_fail_out" \
    || { echo "FAIL: unpadded check-header output missing expected guidance: $chk_fail_out"; exit 1; }

if STUB_HEADER_PAD_BAD_MAGIC=1 CARGO_TARGET_DIR="$work/proj/target" PATH="$stub:$PATH" \
    k2_standalone_check_header_pad "$pdir/k2-daemon" "$work/proj" >/dev/null 2>&1; then
    echo "FAIL: k2_standalone_check_header_pad passed on bad magic"; exit 1
fi


# Static wiring: early check runs before signing in BOTH ARM Step 2 and Intel Step 7.2.
python3 -I - "$here/scripts/lib/build-binaries.sh" "$here/scripts/release.sh" "$here/scripts/lib/release-mac.sh" <<'PY' \
    || { echo "FAIL: early k2_standalone_check_header_pad wiring check failed"; exit 1; }
import sys
bb, rel, rmac = [open(p).read() for p in sys.argv[1:4]]
# ARM Step 2 (and local Intel): build-binaries.sh checks header pad after link and before bundling.
oauth_pos = bb.index('assert_daemon_oauth_not_placeholder "$out/k2-daemon" || return 1')
pad_bb = bb.index('k2_standalone_check_header_pad "$out/k2-daemon" "$PWD" || return 1')
asm_pos = bb.index('k2_daemon_helper_assemble "$app"')
assert oauth_pos < pad_bb < asm_pos, (oauth_pos, pad_bb, asm_pos)
# release.sh runs Step 2 build before Step 3 signing.
step2 = rel.index('k2_build_mac_binaries "target/release/bundle/macos/${K2RN_APP}"')
step3_sign = rel.index('k2_daemon_helper_sign "target/release/bundle/macos/${K2RN_APP}"')
assert step2 < step3_sign, (step2, step3_sign)
# Intel Step 7.2 (both compute-collect and local cross-build, and the
# background collect): release-mac.sh's sign part checks header pad before
# signing, and every path runs that part after the app is collected or built.
sc = rmac[rmac.index('\n_k2_intel_sign_check() {'):]
sc = sc[:sc.index('\n}\n')]
pad_intel = sc.index('k2_standalone_check_header_pad "$(k2_daemon_helper_exe "$app")" "$PROJECT_DIR" || return 1')
sign_intel = sc.index('k2_mac_sign_app "$app" "$identity" "$ent" "$dent" || return 1')
assert pad_intel < sign_intel, (pad_intel, sign_intel)
for fn in ('k2_intel_app_leg', 'k2_intel_collect_bg_start'):
    body = rmac[rmac.index('\n%s() {' % fn):]
    body = body[:body.index('\n}\n')]
    collect_pos = body.index('k2_intel_compute_collect "$app"')
    sign_call = body.index('_k2_intel_sign_check "$app" "$identity" "$ent" "$dent"')
    assert collect_pos < sign_call, (fn, collect_pos, sign_call)
assert rmac.count('k2_mac_sign_app "$app" "$identity" "$ent" "$dent"') == 1
PY

# (b) Short header padding at pack time (exit 65, or the message on any exit)
# fails loudly naming the fix, with no cargo fallback and nothing published,
# in the foreground and the background (start + finish) flows.
pad_fix="not enough Mach-O header padding. The macOS daemon carries its helpers in __K2EMBED only (no cargo fallback): link k2-daemon with -Wl,-headerpad,400"
for rc in 65 1; do
    : > "$work/cargo.log"
    if fb_out="$(STUB_CARGO_LOG="$work/cargo.log" STUB_PACK_FAIL_RC=$rc \
        STUB_PACK_FAIL_MSG="k2-embed-pack: error: inject __K2EMBED failed: not enough Mach-O header padding before first section: need 840 bytes, have 768 bytes" \
        CARGO_TARGET_DIR="$work/proj/target" PATH="$stub:$PATH" \
        k2_build_standalone_macos_daemon "$app" "$work/standalone-fb-fg" "$work/proj" 2>&1)"; then
        echo "FAIL: a pack refused for header padding (exit $rc) passed: $fb_out"; exit 1
    fi
    grep -qF "$pad_fix" <<<"$fb_out" && ! grep -q -- "-p k2-daemon" "$work/cargo.log" && [ ! -e "$work/standalone-fb-fg" ] \
        || { echo "FAIL: header-padding refusal (exit $rc) did not fail loudly with the fix named, or ran cargo / published: $fb_out / $(cat "$work/cargo.log")"; exit 1; }
    if ls "$work"/standalone-fb-fg.pack.*.tmp >/dev/null 2>&1; then
        echo "FAIL: header-padding refusal left a temp pack file behind"; exit 1
    fi
done
fb_stage="$work/stage-fb"
: > "$work/cargo.log"
STUB_CARGO_LOG="$work/cargo.log" STUB_PACK_FAIL_RC=65 \
    STUB_PACK_FAIL_MSG="k2-embed-pack: error: inject __K2EMBED failed: not enough Mach-O header padding before first section" \
    CARGO_TARGET_DIR="$work/proj/target" PATH="$stub:$PATH" \
    k2_standalone_macos_daemon_start "$app" "$fb_stage" "$work/proj" >/dev/null \
    || { echo "FAIL: background start failed for the header-padding refusal test"; exit 1; }
if PATH="$stub:$PATH" k2_standalone_macos_daemon_finish "$app" "$fb_stage" "$work/standalone-fb-bg" > "$work/fb-fin.log" 2>&1; then
    echo "FAIL: background finish passed after a header-padding refusal"; exit 1
fi
grep -qF "$pad_fix" "$fb_stage/build.log" && ! grep -q -- "-p k2-daemon" "$work/cargo.log" && [ ! -e "$work/standalone-fb-bg" ] && [ ! -e "$fb_stage/embed-mode" ] \
    || { echo "FAIL: background header-padding refusal: $(cat "$fb_stage/build.log") / $(cat "$work/cargo.log")"; exit 1; }

# (c) _k2_standalone_pack MUST NOT fall back to cargo on ANY other refusal (exit 1
# without header-padding error: unsigned helper, unknown load cmd, corrupt input).
for non_pad_msg in \
    "k2-embed-pack: error: inject __K2EMBED failed: invalid embedded k2-export Mach-O: missing LC_CODE_SIGNATURE" \
    "k2-embed-pack: error: inject __K2EMBED failed: unrecognized Mach-O load command 0xfe; refusing to relocate blindly" \
    "k2-embed-pack: error: inject __K2EMBED failed: expected 64-bit little-endian Mach-O (0xfeedfacf), got 0xdeadbeef"; do
    : > "$work/cargo.log"
    nofb_out=""
    if nofb_out="$(STUB_CARGO_LOG="$work/cargo.log" STUB_PACK_FAIL_RC=1 STUB_PACK_FAIL_MSG="$non_pad_msg" \
        CARGO_TARGET_DIR="$work/proj/target" PATH="$stub:$PATH" \
        k2_build_standalone_macos_daemon "$app" "$work/standalone-nofb" "$work/proj" 2>&1)"; then
        echo "FAIL: non-padding pack refusal unexpectedly succeeded ($non_pad_msg)"; exit 1
    fi
    if grep -q -- "-p k2-daemon" "$work/cargo.log"; then
        echo "FAIL: non-padding pack refusal fell back to cargo ($non_pad_msg): $(cat "$work/cargo.log")"; exit 1
    fi
    if grep -q "falling back to K2_STANDALONE_EMBED_MODE=cargo" <<<"$nofb_out"; then
        echo "FAIL: non-padding pack refusal logged cargo fallback ($non_pad_msg): $nofb_out"; exit 1
    fi
    [ ! -e "$work/standalone-nofb" ] || { echo "FAIL: non-padding refusal published $work/standalone-nofb"; exit 1; }
done

# Background flow MUST ALSO fail loudly without cargo fallback on non-padding refusal.
nofb_stage="$work/stage-nofb"
: > "$work/cargo.log"
STUB_CARGO_LOG="$work/cargo.log" STUB_PACK_FAIL_RC=1 \
    STUB_PACK_FAIL_MSG="k2-embed-pack: error: inject __K2EMBED failed: unrecognized Mach-O load command 0xfe" \
    CARGO_TARGET_DIR="$work/proj/target" PATH="$stub:$PATH" \
    k2_standalone_macos_daemon_start "$app" "$nofb_stage" "$work/proj" >/dev/null \
    || { echo "FAIL: background start failed for non-padding refusal test"; exit 1; }
if PATH="$stub:$PATH" k2_standalone_macos_daemon_finish "$app" "$nofb_stage" "$work/standalone-nofb-bg" > "$work/nofb-fin.log" 2>&1; then
    echo "FAIL: background finish unexpectedly succeeded on non-padding pack refusal"; exit 1
fi
grep -q "FATAL: k2-embed-pack failed" "$nofb_stage/build.log" \
    || { echo "FAIL: background non-padding refusal missing FATAL in build.log: $(cat "$nofb_stage/build.log")"; exit 1; }
if grep -q -- "-p k2-daemon" "$work/cargo.log"; then
    echo "FAIL: background non-padding pack refusal fell back to cargo: $(cat "$work/cargo.log")"; exit 1
fi
[ ! -e "$work/standalone-nofb-bg" ] || { echo "FAIL: background non-padding refusal published daemon"; exit 1; }
grep -q '^k2_build_standalone_macos_daemon "$PROJECT_DIR/target/release/bundle/macos/${K2RN_APP}" "$DIST_DIR/$MAC_ASSET" "$PROJECT_DIR"$' "$here/scripts/release.sh" \
    || { echo "FAIL: release.sh doesn't build the standalone daemon with the embedded k2-ptyd"; exit 1; }
if grep -q 'cp "$PROJECT_DIR/target/release/k2-daemon" "$DIST_DIR/$MAC_ASSET"' "$here/scripts/release.sh"; then
    echo "FAIL: release.sh still publishes the plain daemon as the standalone asset"; exit 1
fi
# Order: the embed uses the k2-ptyd Step 3 signed, so it comes after it.
sign_line=$(grep -n '^k2_daemon_helper_sign ' "$here/scripts/release.sh" | head -1 | cut -d: -f1)
embed_line=$(grep -n '^k2_build_standalone_macos_daemon ' "$here/scripts/release.sh" | head -1 | cut -d: -f1)
[ -n "$sign_line" ] && [ -n "$embed_line" ] && [ "$embed_line" -gt "$sign_line" ] \
    || { echo "FAIL: release.sh embeds k2-ptyd before Step 3 signs it"; exit 1; }

grep -q '^k2_daemon_helper_verify_shipped_ptyd "$K2RN_APP"$' "$here/scripts/release.sh" || { echo "FAIL: release.sh doesn't check the notarized app's k2-ptyd"; exit 1; }
grep -q '^k2_daemon_helper_verify_tarball_ptyd "target/release/bundle/macos/${K2RN_APP_TARBALL}"$' "$here/scripts/release.sh" || { echo "FAIL: release.sh doesn't check the update bundle's k2-ptyd"; exit 1; }
grep -q '^k2_daemon_helper_verify_shipped_export "$K2RN_APP"$' "$here/scripts/release.sh" || { echo "FAIL: release.sh doesn't check the notarized app's k2-export"; exit 1; }
grep -q '^k2_daemon_helper_verify_tarball_export "target/release/bundle/macos/${K2RN_APP_TARBALL}"$' "$here/scripts/release.sh" || { echo "FAIL: release.sh doesn't check the update bundle's k2-export"; exit 1; }
grep -q '^k2_daemon_helper_verify_shipped_deckrender "$K2RN_APP"$' "$here/scripts/release.sh" || { echo "FAIL: release.sh doesn't check the notarized app's k2-deckrender"; exit 1; }
grep -q '^k2_daemon_helper_verify_tarball_deckrender "target/release/bundle/macos/${K2RN_APP_TARBALL}"$' "$here/scripts/release.sh" || { echo "FAIL: release.sh doesn't check the update bundle's k2-deckrender"; exit 1; }
grep -q '^k2_daemon_helper_verify_shipped_scenerender "$K2RN_APP"$' "$here/scripts/release.sh" || { echo "FAIL: release.sh doesn't check the notarized app's k2-scenerender"; exit 1; }
grep -q '^k2_daemon_helper_verify_tarball_scenerender "target/release/bundle/macos/${K2RN_APP_TARBALL}"$' "$here/scripts/release.sh" || { echo "FAIL: release.sh doesn't check the update bundle's k2-scenerender"; exit 1; }
grep -q '^k2_daemon_helper_verify_shipped_pane "$K2RN_APP"$' "$here/scripts/release.sh" || { echo "FAIL: release.sh doesn't check the notarized app's agent pane"; exit 1; }
grep -q '^k2_daemon_helper_verify_tarball_pane "target/release/bundle/macos/${K2RN_APP_TARBALL}"$' "$here/scripts/release.sh" || { echo "FAIL: release.sh doesn't check the update bundle's agent pane"; exit 1; }
echo "ok: release k2-ptyd, k2-export, k2-deckrender, k2-scenerender, agent pane and k5-cli checks; the standalone daemon packs K2_EMBED_V2 with the pane"
