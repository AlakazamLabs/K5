#!/usr/bin/env bash
# "Add model" (`model ...`): the bites. Each one takes one guard away, and
# the test that pins it must FAIL. Guards that don't touch each other are
# taken away in one build: every bite names its own test, so each one is
# still proved on its own. The files are put back from a copy. Run on a
# compute node from a clean checkout:
#   bash scripts/test/add-model-bites.sh
# BITE_DRY=1 only checks that each change applies.
set -uo pipefail
cd "$(dirname "$0")/../.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
T="$(mktemp -d)"; pass=0; fail=0; FILES=(); TESTS=(); NAMES=()
D=crates/k2-daemon/src; A=$D/permission/actions/models.rs; R=$D/model_routes.rs; M=$D/model_test.rs

bite() { # <name> <file> <old> <new> <test>
    local copy; copy="$T/$(printf '%s' "$2" | tr / _)"
    if [ ! -e "$copy" ]; then cp "$2" "$copy"; FILES+=("$2"); fi
    if python3 - "$2" "$3" "$4" <<'PY'
import sys
p, old, new = sys.argv[1:4]
s = open(p).read()
if s.count(old) != 1:
    sys.exit(1)
open(p, "w").write(s.replace(old, new, 1))
PY
    then NAMES+=("$1"); TESTS+=("$5")
    else echo "BITE $1: the line to change wasn't found once (stale bite)"; fail=$((fail + 1)); fi
}

build() { # <nextest target args...>: run the tests named since the last build
    local log="$T/log" i filter=""
    if [ -n "${BITE_DRY:-}" ]; then
        for i in "${!NAMES[@]}"; do echo "BITE ${NAMES[$i]}: applies"; pass=$((pass + 1)); done
    elif [ "${#NAMES[@]}" -gt 0 ]; then
        for i in "${!TESTS[@]}"; do filter="$filter${filter:+ | }test(/${TESTS[$i]}\$/)"; done
        RUSTFLAGS="${RUSTFLAGS:-} --cap-lints allow" cargo nextest run --locked --no-fail-fast -p "${PKG:-k2-daemon}" "$@" -E "$filter" >"$log" 2>&1
        if grep -qE '^error(\[E|: could not compile)' "$log"; then echo "the build broke:"; grep -E -A6 '^error' "$log" | head -30; fi
        for i in "${!NAMES[@]}"; do
            if grep -qE "^ *(FAIL|TRY [0-9]+ FAIL|TIMEOUT) .*${TESTS[$i]}" "$log"; then echo "BITE ${NAMES[$i]}: caught by ${TESTS[$i]}"; pass=$((pass + 1))
            else echo "BITE ${NAMES[$i]}: NOT caught by ${TESTS[$i]}"; tail -5 "$log"; fail=$((fail + 1)); fi
        done
    fi
    for i in "${FILES[@]}"; do cp "$T/$(printf '%s' "$i" | tr / _)" "$i"; rm "$T/$(printf '%s' "$i" | tr / _)"; done
    FILES=(); TESTS=(); NAMES=()
}

# ── one build: guards apart from each other ──
bite "an admin agent may add a model" $A 'Answerer::AdminAgent(_) => None,' 'Answerer::AdminAgent(_) => Some("agent".into()),' no_agent_answers_one_not_even_a_k5_admin_agent
bite "a script changed since the card is added" $A 'if *want != have =>' 'if *want != have && false =>' a_script_is_the_owners_to_allow_and_starts_only_as_it_was_read
bite "a changed flag keeps the old test" $R 'if same && old.runs_hash == now.runs_hash {' 'if true || (same && old.runs_hash == now.runs_hash) {' a_new_name_keeps_the_test_and_a_new_flag_does_not
bite "every agent sees every draft" $R 'Some(ws) => s.workspace_id.as_ref() == Some(ws),' 'Some(_) => true,' drafts_are_their_agents_own_and_a_member_only_looks
bite "a shared file names this computer" $R '*f = n.into();' 'let _ = n;' a_shared_file_holds_no_secret_and_no_place_on_this_computer
bite "the server default isn't named" $R 'server_default: is_it(' 'server_default: false && is_it(' the_servers_default_model_is_named
bite "a removal doesn't say who uses it" $R '.filter(|(_, word)| is_it(word))' '.filter(|(_, word)| is_it(word) && false)' a_removal_names_who_uses_it_and_takes_one_yes
bite "a test writes to a real Thread" $M 'if field("addr") != run.addr {' 'if false {' a_tests_passport_opens_nothing
bite "an answer on the screen counts as unsent" $M ' && !shows_answer(rows)' '' an_answer_on_the_screen_is_not_an_unsent_message
bite "a fresh Ollama's LLM is drafted without more room" $R 'local::raise_line(s, m, least), draft(&name), doubt(s, m));' 'local::raise_line(s, m, least), draft(&m.name), doubt(s, m));' what_to_run_next_works_as_it_is_printed
bite "an LLM too small for what it is told isn't named" $M 'm.context.filter(|c| *c < least)?' 'm.context.filter(|c| *c < least && false)?' an_llm_too_small_for_what_it_is_told_is_named
bite "a key on the screen is shown" $M 'out = out.replace(k.as_str(), "[key]");' 'let _ = k;' a_key_is_kept_off_the_screen_and_a_refused_one_is_told
bite "a missing key isn't named" $M '.filter(|v| !v.is_empty()).map(|v| (n.clone(), v)).ok_or_else(|| n.clone())' '.or(Some(String::new())).map(|v| (n.clone(), v)).ok_or_else(|| n.clone())' a_test_gets_its_own_workspaces_key_and_never_anothers
bite "a change of flags passes as a rename" $A 'all(|c| c.setting == "name") && was.runs_hash == now.runs_hash' 'any(|c| c.setting == "name")' a_renames_card_says_the_old_name_and_the_new_one
build --lib

# ── one build: the rest ──
bite "an untested draft is added" $R 'None if anyway => {}' 'None if true => {}' an_agents_draft_becomes_a_model_by_one_yes
bite "a changed script still starts" crates/k2-core/src/models/engine.rs 'Ok(have) if have == want => None,' 'Ok(_) if true => None,' a_script_is_the_owners_to_allow_and_starts_only_as_it_was_read
build --lib

# ── k2-core ──
bite "the room ignores the memory" crates/k2-core/src/models/local.rs '(Some(have), Some(need)) => need <= have,' '(Some(have), Some(need)) => need <= have || true,' the_room_fits_the_computer
bite "a size too small for the instructions is offered" crates/k2-core/src/models/local.rs '.filter(|c| *c >= least && *c <= most).find(fits).unwrap_or(least)' '.filter(|c| *c <= most).find(fits).unwrap_or(8_192)' the_room_holds_the_programs_own_instructions
PKG=k2-core build --lib

# ── the real dispatcher, a program that loads for two seconds ──
bite "the first message is typed while it loads" $D/workspace_msg.rs '    crate::session_preset::wait_for_start(live);
' '' the_first_message_waits_until_the_model_can_read
build --test it_chat

echo "add-model bites: $pass caught, $fail not"
[ "$fail" = 0 ]
