#!/usr/bin/env bash
# pane-spawn-sites.sh — every PTY spawn site in k2-core and k2-daemon is on
# the checked-in list (scripts/ci/pane-spawn-sites.txt) with a verdict, so a
# new launch path can't skip the agent pane's choke point unseen
# (§3.4; S8b). No cargo: it reads source only.
#
#   scripts/ci/pane-spawn-sites.sh check      the tree matches the list
#   scripts/ci/pane-spawn-sites.sh selftest   the check fails where it
#                                             must: a new site, a second
#                                             call, a stale entry, a verdict
#                                             the code contradicts, a bypass
#                                             anywhere but the legacy route,
#                                             a caller of the dead tombstone,
#                                             a test site listed as code; and
#                                             skips comments, strings,
#                                             definitions
#   scripts/ci/pane-spawn-sites.sh found      what the walk finds
#
# The walk (scripts/ci/pane_spawn_sites.py; its header has the call shapes)
# keys each site by file, function and shape, never by line. It does not
# see a function passed as a value (no parenthesis after its name) or a
# call a macro builds. k2-core's `pane::launch` test
# `the_spawn_site_check_passes_and_fails_first` runs `selftest` under cargo.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
PY="$ROOT/scripts/ci/pane_spawn_sites.py"
LIST="$ROOT/scripts/ci/pane-spawn-sites.txt"

fails=0
pass() { echo "  ok   $1"; }
fail() { echo "  FAIL $1" >&2; [ -n "${2:-}" ] && printf '%s\n' "$2" | sed 's/^/       /' >&2; fails=$((fails + 1)); }

# expect <want: ok|fail> <what> <needle or ""> <args…>
expect() {
    local want="$1" what="$2" needle="$3"
    shift 3
    local out rc=0
    out="$(python3 "$PY" "$@" 2>&1)" || rc=$?
    if [ "$want" = ok ] && [ "$rc" -eq 0 ]; then
        pass "$what"
    elif [ "$want" = fail ] && [ "$rc" -eq 1 ] && { [ -z "$needle" ] || [[ "$out" == *"$needle"* ]]; }; then
        pass "$what"
    else
        fail "$what (want $want, rc=$rc)" "$out"
    fi
}

selftest() {
    local t
    t="$(mktemp -d "${TMPDIR:-/tmp}/pane-spawn-sites.XXXXXX")"
    trap 'rm -rf "$t"' RETURN
    local core="$t/crates/k2-core/src" daemon="$t/crates/k2-daemon/src"
    mkdir -p "$core/terminal" "$daemon/deep/er" "$daemon/routes/tests"
    cat > "$core/terminal/daemon_pty.rs" <<'RS'
impl DaemonPtySession {
    pub fn spawn(cfg: DaemonPtyConfig) -> Result<(), ()> {
        // DaemonPtySession::spawn( in a comment is not a call
        let s = "DaemonPtySession::spawn(";
        let c = '{';
        owner.request(Request::Spawn { sid });
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    fn helper() { DaemonPtySession::spawn(cfg); }
}
RS
    cat > "$daemon/door.rs" <<'RS'
/// Calls `spawn_session(` in a doc line: not a call.
pub fn spawn_session(req: Req) -> R { spawn_session_locked(req) }
fn spawn_session_locked(req: Req) -> R { cfg.pane = for_door_b(a); DaemonPtySession::spawn(cfg) }
pub fn spawn_agent_session_v2_blocking(req: Req) -> R { spawn_agent_session_v2_with(req) }
fn start_login() { DaemonPtySession::spawn(DaemonPtyConfig { ..Default::default() }) }
RS
    mkdir -p "$core/workspace"
    cat > "$core/workspace/wake_prompts.rs" <<'RS'
pub fn spawn_wake_headless(a: &str) -> R { let m = terminal::shared(); m.create(a) }
RS
    cat > "$daemon/deep/er/site.rs" <<'RS'
fn fire() {
    let r = r#"handle_v2_spawn(""#;
    let o = crate::spawn::spawn_agent_session_v2_blocking(req);
}
#[cfg(all(test, unix))]
mod t { #[test] fn x() { handle_v2_spawn(b); } }
#[cfg(all(test, target_os = "linux"))]
mod u { fn y() { handle_v2_spawn(b); } }
RS
    cat > "$daemon/routes/tests/a.rs" <<'RS'
fn t() { handle_v2_spawn(b); }
RS
    cat > "$daemon/terminal_lifecycle_routes.rs" <<'RS'
fn handle_create() { let mut m = terminal::shared(); m.create_with_env(a); m.create(b); }
fn opens() { std::fs::OpenOptions::new().create(true); }
RS
    cat > "$t/list.txt" <<'TXT'
# fixture
rewrite crates/k2-core/src/terminal/daemon_pty.rs spawn Request::Spawn  # below
test crates/k2-core/src/terminal/daemon_pty.rs helper DaemonPtySession::spawn
rewrite crates/k2-daemon/src/door.rs spawn_session spawn_session_locked
rewrite crates/k2-daemon/src/door.rs spawn_session_locked DaemonPtySession::spawn
rewrite crates/k2-daemon/src/door.rs spawn_agent_session_v2_blocking spawn_agent_session_v2_*
never crates/k2-daemon/src/door.rs start_login DaemonPtySession::spawn
bypass crates/k2-core/src/workspace/wake_prompts.rs spawn_wake_headless .create
rewrite crates/k2-daemon/src/deep/er/site.rs fire spawn_agent_session_v2_*
test crates/k2-daemon/src/deep/er/site.rs x handle_v2_spawn*
test crates/k2-daemon/src/deep/er/site.rs y handle_v2_spawn*
test crates/k2-daemon/src/routes/tests/a.rs t handle_v2_spawn*
bypass crates/k2-daemon/src/terminal_lifecycle_routes.rs handle_create create_with_env
bypass crates/k2-daemon/src/terminal_lifecycle_routes.rs handle_create .create
TXT
    echo "pane-spawn-sites selftest:"
    expect ok "the fixture tree matches its list (comments, doc lines, strings, chars and definitions skipped; any depth; tests named)" "" --root "$t" --list "$t/list.txt" check

    cat > "$daemon/deep/er/new_door.rs" <<'RS'
fn sneaky() {
    k2_core::terminal::DaemonPtySession::spawn(cfg);
}
RS
    expect fail "a new site that isn't listed fails" "new spawn site, not on the list: crates/k2-daemon/src/deep/er/new_door.rs sneaky DaemonPtySession::spawn" --root "$t" --list "$t/list.txt" check
    echo "never crates/k2-daemon/src/deep/er/new_door.rs sneaky DaemonPtySession::spawn" >> "$t/list.txt"
    expect ok "listed, it passes" "" --root "$t" --list "$t/list.txt" check

    for shape in 'tty::new(o)' 'owner.request(Request::Spawn { a })' 'm.create_with_env(x)' 'handle_v2_spawn_as(p, b)' 'spawn_session_locked(r)' 'TerminalManager::create(&mut m, a)' 'SandboxBackend::spawn(&b, r)' 'libc::openpty(&mut m, &mut s)'; do
        printf 'fn other() { %s; }\n' "$shape" > "$daemon/deep/er/shape.rs"
        expect fail "a new call to ${shape%%(*} fails" "new spawn site" --root "$t" --list "$t/list.txt" check
    done
    rm "$daemon/deep/er/shape.rs"
    printf 'fn other() { let mut m = terminal::shared(); m.create(a); }\n' > "$daemon/deep/er/shape.rs"
    expect fail "a new .create( on the legacy manager fails" "other .create" --root "$t" --list "$t/list.txt" check
    rm "$daemon/deep/er/shape.rs"

    printf 'fn sneaky() {\n    k2_core::terminal::DaemonPtySession::spawn(cfg);\n    k2_core::terminal::DaemonPtySession::spawn(cfg2);\n}\n' > "$daemon/deep/er/new_door.rs"
    expect fail "a second call of a listed shape in a listed function fails" "2 call(s) of this shape, listed as 1" --root "$t" --list "$t/list.txt" check
    sed -i.bak 's/^never crates\/k2-daemon\/src\/deep\/er\/new_door.rs sneaky DaemonPtySession::spawn$/never crates\/k2-daemon\/src\/deep\/er\/new_door.rs sneaky DaemonPtySession::spawn x2/' "$t/list.txt"
    expect ok "listed with its count, it passes" "" --root "$t" --list "$t/list.txt" check

    rm "$daemon/deep/er/new_door.rs"
    expect fail "a listed site that is gone fails" "listed but not found" --root "$t" --list "$t/list.txt" check
    sed -i.bak '/new_door.rs/d' "$t/list.txt"

    sed -i.bak 's/^never crates\/k2-daemon\/src\/door.rs start_login/rewrite crates\/k2-daemon\/src\/door.rs start_login/' "$t/list.txt"
    expect fail "a choke-point call listed rewrite with no door's word fails" "gives no door's word" --root "$t" --list "$t/list.txt" check
    sed -i.bak 's/^rewrite crates\/k2-daemon\/src\/door.rs start_login/never crates\/k2-daemon\/src\/door.rs start_login/' "$t/list.txt"
    sed -i.bak 's/^rewrite crates\/k2-daemon\/src\/door.rs spawn_session_locked/never crates\/k2-daemon\/src\/door.rs spawn_session_locked/' "$t/list.txt"
    expect fail "a site listed never that gives a door's word fails" "listed never, but the function gives a door's word" --root "$t" --list "$t/list.txt" check
    sed -i.bak 's/^never crates\/k2-daemon\/src\/door.rs spawn_session_locked/rewrite crates\/k2-daemon\/src\/door.rs spawn_session_locked/' "$t/list.txt"

    printf 'use crate::workspace::wake_prompts::spawn_wake_headless;\nfn revive() { let x = 1; }\n' > "$daemon/deep/er/revive.rs"
    expect fail "a path to the dead tombstone fails" "names the dead" --root "$t" --list "$t/list.txt" check
    printf 'fn revive() { spawn_wake_headless("a"); }\n' > "$core/workspace/revive.rs"
    rm "$daemon/deep/er/revive.rs"
    expect fail "a bare call of the dead tombstone in its crate fails" "calls the dead" --root "$t" --list "$t/list.txt" check
    rm "$core/workspace/revive.rs"

    sed -i.bak 's/^test crates\/k2-daemon\/src\/routes\/tests\/a.rs/rewrite crates\/k2-daemon\/src\/routes\/tests\/a.rs/' "$t/list.txt"
    expect fail "test code listed as code fails" "test code, listed as rewrite" --root "$t" --list "$t/list.txt" check
    sed -i.bak 's/^rewrite crates\/k2-daemon\/src\/routes\/tests\/a.rs/test crates\/k2-daemon\/src\/routes\/tests\/a.rs/' "$t/list.txt"

    # A test fn named like a production one, with the same call: the
    # production call is still code, listed test or not.
    printf 'fn x() { handle_v2_spawn(c); }\n' >> "$daemon/deep/er/site.rs"
    expect fail "a production call under a test function's name is not test code" "site.rs x handle_v2_spawn*: listed as test, but it is not test code" --root "$t" --list "$t/list.txt" check
    sed -i.bak '$d' "$daemon/deep/er/site.rs"
    # A commented-out test module includes nothing: its file is code.
    printf '// #[cfg(test)] mod hidden;\n' >> "$daemon/door.rs"
    mkdir -p "$daemon/door"
    printf 'fn h() { handle_v2_spawn(b); }\n' > "$daemon/door/hidden.rs"
    expect fail "a commented-out test module is no test module" "new spawn site, not on the list: crates/k2-daemon/src/door/hidden.rs h handle_v2_spawn* (classify it: rewrite" --root "$t" --list "$t/list.txt" check
    rm -r "$daemon/door"
    sed -i.bak '/^\/\/ /d' "$daemon/door.rs"

    sed -i.bak 's/^rewrite crates\/k2-daemon\/src\/deep\/er\/site.rs/bypass crates\/k2-daemon\/src\/deep\/er\/site.rs/' "$t/list.txt"
    expect fail "a bypass anywhere but the legacy route fails" "the one bypass" --root "$t" --list "$t/list.txt" check
    sed -i.bak 's/^bypass crates\/k2-daemon\/src\/deep\/er\/site.rs/rewrite crates\/k2-daemon\/src\/deep\/er\/site.rs/' "$t/list.txt"

    echo "maybe crates/k2-daemon/src/door.rs x y" >> "$t/list.txt"
    expect fail "a bad line fails" "want '<verdict>" --root "$t" --list "$t/list.txt" check
    sed -i.bak '$d' "$t/list.txt"
    expect ok "back to the fixture, it passes" "" --root "$t" --list "$t/list.txt" check

    # The real tree must fail against the real list less one door A site.
    grep -v ' crates/k2-daemon/src/heartbeat_launch.rs run_resume_and_fire ' "$LIST" > "$t/real-less-one.txt"
    expect fail "the real tree, its list less the heartbeat fire, fails" "new spawn site, not on the list: crates/k2-daemon/src/heartbeat_launch.rs run_resume_and_fire" --root "$ROOT" --list "$t/real-less-one.txt" check
    expect ok "the real tree matches its list" "" --root "$ROOT" --list "$LIST" check

    if [ "$fails" -ne 0 ]; then
        echo "pane-spawn-sites selftest: $fails FAILED" >&2
        return 1
    fi
    echo "pane-spawn-sites selftest: all passed"
}

case "${1:-check}" in
    check) python3 "$PY" --root "$ROOT" --list "$LIST" check ;;
    found) python3 "$PY" --root "$ROOT" found ;;
    selftest) selftest ;;
    *) echo "pane-spawn-sites.sh: unknown command: $1 (check, selftest, found)" >&2; exit 2 ;;
esac
