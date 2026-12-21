#!/usr/bin/env bash
# "Add model" (`model ...`): the bites. Each one takes one guard away, alone,
# and the test that pins it must FAIL; then the file is put back from a copy.
# One build per bite, so a failure is that bite's and no other's. Run on a
# compute node from a clean checkout:
#   bash scripts/test/add-model-bites.sh
# BITE_RANGE=FROM-TO[,FROM-TO…] runs those bites (1-based, in file order), so
# the set splits across jobs. BITE_DRY=1 only checks that each change applies.
set -uo pipefail
cd "$(dirname "$0")/../.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
T="$(mktemp -d)"; pass=0; fail=0; idx=0
D=crates/k2-daemon/src; A=$D/permission/actions/models.rs; R=$D/model_routes.rs; M=$D/model_test.rs

bite() { # <name> <file> <old> <new> <test> [<package> <target...>]
    local name="$1" file="$2" old="$3" new="$4" test="$5"; shift 5
    local pkg="${1:-k2-daemon}"; [ $# -gt 0 ] && shift; local target=("$@"); [ ${#target[@]} -gt 0 ] || target=(--lib)
    idx=$((idx + 1))
    if [ -n "${BITE_RANGE:-}" ]; then
        local part in=0
        for part in ${BITE_RANGE//,/ }; do
            if [ "$idx" -ge "${part%-*}" ] && [ "$idx" -le "${part#*-}" ]; then in=1; fi
        done
        [ "$in" = 1 ] || return 0
    fi
    local copy="$T/copy" log="$T/log"
    cp "$file" "$copy"
    if ! python3 - "$file" "$old" "$new" <<'PY2'
import sys
p, old, new = sys.argv[1:4]
s = open(p).read()
if s.count(old) != 1:
    sys.exit(1)
open(p, "w").write(s.replace(old, new, 1))
PY2
    then echo "BITE $idx $name: STALE (the line to change wasn't found once)"; fail=$((fail + 1)); return 0; fi
    if [ -n "${BITE_DRY:-}" ]; then
        echo "BITE $idx $name: applies"; pass=$((pass + 1))
    else
        # The flags the tests are built with, so a warm build is used again.
        cargo nextest run --locked --no-fail-fast -p "$pkg" "${target[@]}" -E "test(/${test}\$/)" >"$log" 2>&1
        if grep -qE '^error(\[E|: could not compile)' "$log"; then
            echo "BITE $idx $name: BUILD BROKE"; grep -E -A6 '^error' "$log" | head -12; fail=$((fail + 1))
        elif grep -qE "^ *(FAIL|TRY [0-9]+ FAIL|TIMEOUT) .*${test}" "$log"; then
            why="$(grep -A2 'panicked at' "$log" | grep -vE 'panicked at|^--$' | head -1 | sed 's/^ *//' | cut -c1-200)"
            echo "BITE $idx $name: CAUGHT by $test | $why"; pass=$((pass + 1))
        else
            echo "BITE $idx $name: MISSED by $test"; grep -E 'Summary|PASS .*'"$test" "$log" | tail -2; fail=$((fail + 1))
        fi
    fi
    cp "$copy" "$file"
}

# ── k2-daemon ──
bite "an admin agent may add a model" $A 'Answerer::AdminAgent(_) => None,' 'Answerer::AdminAgent(_) => Some("agent".into()),' no_agent_answers_one_not_even_a_k5_admin_agent
bite "a program changed since the card is added" $A 'Ok(_) => Some(format!("{shown} changed after it was asked for")),' 'Ok(_) => None,' a_pinned_program_changed_after_the_ask_is_not_added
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

bite "an untested draft is added" $R 'None if anyway => {}' 'None if true => {}' an_agents_draft_becomes_a_model_by_one_yes
bite "a changed script still starts" crates/k2-core/src/models/engine.rs '    if file_sha256(src).map_err(unreadable)? != want {' '    if false {' a_script_is_the_owners_to_allow_and_starts_only_as_it_was_read

# ── k2-core ──
bite "the room ignores the memory" crates/k2-core/src/models/local.rs '(Some(have), Some(need)) => need <= have,' '(Some(have), Some(need)) => need <= have || true,' the_room_fits_the_computer k2-core
bite "a size too small for the instructions is offered" crates/k2-core/src/models/local.rs '.filter(|c| *c >= least && *c <= most).find(fits).unwrap_or(least)' '.filter(|c| *c <= most).find(fits).unwrap_or(8_192)' the_room_holds_the_programs_own_instructions k2-core

# ── what runs is what was allowed, and nothing else reaches out ──
C=crates/k2-core/src/models; RV=$C/review.rs
bite "a file the server's user can change is installed" $RV "let installed = !agents && systems(&r.real, home) && r.links.iter().all(|l| l.parent().is_some_and(|d| systems(d, home)));" "let installed = !agents;" only_what_the_system_alone_can_change_is_installed k2-core
bite "a link counts by where it leads only" $RV "let installed = !agents && systems(&r.real, home) && r.links.iter().all(|l| l.parent().is_some_and(|d| systems(d, home)));" "let installed = !agents && systems(&r.real, home);" a_link_counts_by_the_folder_it_stands_in k2-core
bite "a launcher at a link on the way passes" $RV "    for at in r.links.iter().chain([&r.real]) {
        if let Some(why) = name_runs_text(at) {
            return Err(why);
        }
    }
    let open" "    for at in [&r.real] {
        if let Some(why) = name_runs_text(at) {
            return Err(why);
        }
    }
    let open" a_link_counts_by_the_folder_it_stands_in k2-core
bite "find runs what it is handed and passes" $RV '"find", "arch", "sandbox-exec",' '"arch", "sandbox-exec",' a_shell_as_the_program_is_refused_with_what_to_do k2-core
bite "MZ passes for a program on Unix" $RV 'b"#!", b"\x7fELF",' 'b"#!", b"MZ", b"\x7fELF",' a_file_with_no_hash_bang_is_a_program_or_nothing k2-core
bite "a fat 64-bit Mach-O is refused" $RV 'b"\xca\xfe\xba\xbf", ' '' a_file_with_no_hash_bang_is_a_program_or_nothing k2-core
bite "a link to nothing isn't followed" $RV '                Ok(target) => {
                    links.push(next);' '                Ok(_) if !next.exists() => {
                    exists = false;
                    real = next;
                }
                Ok(target) => {
                    links.push(next);' a_path_leads_where_its_links_lead_there_or_not k2-core
bite "the card reads the file as it is now" $RV "    (have == sha256 && head.starts_with(b\"#!\")).then(|| script_text(&head).ok()).flatten()" "    let _ = have;
    head.starts_with(b\"#!\").then(|| script_text(&head).ok()).flatten()" a_card_reads_only_the_pinned_bytes k2-core
bite "a package's program runs as a copy" crates/k2-core/src/models/engine.rs '        if p.in_place {' '        if false {' a_pinned_package_program_starts_where_it_is k2-core
bite "the card's script is the live file's" crates/k2-daemon/src/model_routes.rs 'Ok(review::Program { script: review::pinned_text(&path, sha), loose: true,' 'Ok(review::Program { script: program_of(p).ok().and_then(|g| g.script), loose: true,' a_card_shows_the_pinned_script_and_nothing_put_there_since
bite "a dangling link is judged where it stands" crates/k2-daemon/src/agent_isolation.rs '        let why = r.links.iter().chain([&r.real]).find_map(|at| k2_core::agent_fence::resolved_refusal(&v, at, p));' '        let why = k2_core::agent_fence::resolved_refusal(&v, &dunce::canonicalize(p).unwrap_or_else(|_| p.clone()), p);' an_agent_names_no_program_in_another_agents_folder
bite "a fenced agent's own package passes" crates/k2-daemon/src/model_routes.rs '    program.package.as_deref().is_some_and(changes) || program.links.iter().any(|l| l.parent().is_some_and(changes))' '    program.package.as_deref().is_some_and(changes)' a_fenced_agent_names_no_package_it_could_change
bite "what left the tree and its mark outlives the test" $M '            if leader > 1 && session == leader && session != libc::getsid(0) {' '            if false {' what_a_test_started_ends_even_when_it_forgot_its_mark
bite "an unpinned model starts by a name" $D/session_preset.rs '            None => model.installed_program()?,' '            None => None,' the_program_kept_is_the_one_looked_at
bite "an installed program isn't checked at a start" crates/k2-core/src/models/engine.rs '        super::review::still_installed(&file).map_err(|why| format!("{why}; ask for {} again", self.name))?;' '' an_unpinned_model_starts_only_an_installed_program_by_its_path k2-core
bite "an installed program keeps the name it was found by" $R '    let mut keep = vec![real.clone()];' '    let mut keep = p.find.clone();' the_program_kept_is_the_one_looked_at
bite "a program file is read through a link" $RV 'custom_flags(&mut open, libc::O_NOFOLLOW | libc::O_NONBLOCK);' 'custom_flags(&mut open, libc::O_NONBLOCK);' a_program_file_is_read_only_as_itself k2-core
bite "a file of any size is read" $RV '    if m.len() > MAX_PROGRAM {' '    if false {' a_program_file_is_read_only_as_itself k2-core
bite "the pin follows a link the card doesn't" crates/k2-core/src/models/engine.rs '    super::review::stream(super::review::open_plain(path)?, 0, None).map(|(h, _)| h)' '    super::review::stream(std::fs::File::open(path)?, 0, None).map(|(h, _)| h)' a_pin_reads_only_the_file_itself k2-core
bite "a Windows launcher by its .cmd name passes" $RV '[".exe", ".cmd", ".bat", ".com", ".ps1"]' '[".exe"]' a_shell_as_the_program_is_refused_with_what_to_do k2-core
bite "a package hides any script it can't show" $RV '            Err(_) if package.is_some() && head.len() as u64 > MAX_SCRIPT => None,' '            Err(_) if package.is_some() => None,' only_what_the_system_alone_can_change_is_installed k2-core
bite "only the first name is looked at" $RV 'p.find.iter().find_map(|f| name_runs_text(Path::new(f)))' 'p.find.iter().take(1).find_map(|f| name_runs_text(Path::new(f)))' a_shell_as_the_program_is_refused_with_what_to_do k2-core
bite "a versioned interpreter passes" $RV '(runs(name) || runs(bare))' 'runs(name)' a_shell_as_the_program_is_refused_with_what_to_do k2-core
bite "a login before an @ makes another host look local" crates/k2-core/src/models/profile.rs '&& to_here && plain' '&& plain' a_loopback_url_is_this_computer_and_nothing_else k2-core
bite "a pinned program starts where anybody can change it" crates/k2-core/src/models/engine.rs '    if file_sha256(&copy).is_ok_and(|have| have == want) {
        return Ok(copy);
    }' '    if copy.exists() {
        return Ok(copy);
    }' a_pinned_program_starts_as_a_private_copy_of_what_was_checked k2-core
bite "a server's name can be a shell line" $C/local.rs "        && !name.starts_with('-')" '' a_servers_names_are_words_and_there_are_not_too_many k2-core
bite "the daemon's copy isn't what starts" $D/session_preset.rs '        Ok(checked.map(|p| p.to_string_lossy().into_owned()).or(program))' '        Ok(program.or(checked.map(|p| p.to_string_lossy().into_owned())))' a_script_is_the_owners_to_allow_and_starts_only_as_it_was_read
bite "a sandboxed agent tests" $R 'if c.sandboxed && reaches_out {' 'if false && reaches_out {' a_sandboxed_agent_tests_and_finds_nothing_outside_its_sandbox
bite "an agent names another agent's program" $R '    in_reach(c, &checked.profile)?;' '    in_reach(c, &checked.profile).ok();' an_agent_names_no_program_in_another_agents_folder
bite "an unreadable pin is a yes" $A "Err(e) => Some(format!(\"{shown} can't be read: {e}\"))," 'Err(_) => None,' a_pin_that_cant_be_checked_is_a_no
bite "a phone adds what takes the Owner" $R 'if !owner_needed.is_empty() && c.phone {' 'if false && c.phone {' the_owners_own_add_waits_for_a_computer_when_it_comes_from_a_phone
bite "a test of another file is kept" $R 'let same_file = tested(s).is_some_and(|t| t.program_sha256.is_some() && t.program_sha256 == now);' 'let same_file = true;' a_script_is_the_owners_to_allow_and_starts_only_as_it_was_read
bite "an agent asks another computer's server" $R 'if c.ws.is_some() && which.is_some_and(' 'if false && which.is_some_and(' an_agent_asks_no_other_computers_model_server
bite "any number of looks at once" $D/model_find.rs 'if n >= MOST_LOOKS {' 'if false {' only_a_few_looks_run_at_once
bite "a second message doesn't wait for the first" $D/session_preset.rs '|s| matches!(s, Waiting::By(t) if t.id() != std::thread::current().id())' '|_| false' the_prompt_wait_is_one_and_the_rest_go_after_it
bite "what a test started outlives it" $M 'unsafe { libc::kill(pid as i32, libc::SIGKILL) };' 'let _ = pid;' what_a_test_started_ends_even_when_it_left_the_tree
bite "what it said keeps a key" $M '        let (text, try_this) = (hide(&text, &self.keys), try_this.map(|t| hide(&t, &self.keys)));' '' a_key_is_kept_off_a_wrapped_screen_and_off_what_it_said
bite "a key over two rows is shown" $M '                rows[i] = format!("{}[key]", &a[..at]);' '                let _ = at;' a_key_is_kept_off_a_wrapped_screen_and_off_what_it_said
bite "any verb's --from reads a file" crates/k5-cli/src/families/model.rs '    if rest.next() != Some("draft") {
        return None;
    }' '    let _ = rest.next();' only_drafts_from_names_a_file k5-cli
bite "model --help needs a passport" crates/k5-cli/src/tools.rs '            "help" | "--help" | "-h" => "",
            _ => "models",' '            _ => "models",' a_few_rows k5-cli

bite "a retired agent's model test starts" $M '        if let Some(why) = crate::retire_guard::spawn_refusal(whose, &self.place.folder, &self.addr) {' '        if let Some(why) = crate::retire_guard::spawn_refusal(whose, &self.place.folder, &self.addr).filter(|_| false) {' a_retired_agents_test_does_not_start
# ── the real dispatcher, a program that loads for two seconds ──
bite "the first message is typed while it loads" $D/session_preset.rs '    wait_for_start(live);
    then()' '    then()' the_first_message_waits_until_the_model_can_read k2-daemon --test it_chat

echo "add-model bites${BITE_RANGE:+ $BITE_RANGE}: $pass caught, $fail not"
[ "$fail" = 0 ]
