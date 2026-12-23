//! The help pages, with commands an agent can copy.

/// The service's public name, for every text that says it: this is the one
/// place it is spelled out.
pub const SERVICE: &str = "K5 Compute";

/// The page of `k5c --help`.
pub fn all() -> String {
    ALL.replace("{service}", SERVICE)
}

const ALL: &str = "\
k5c: run commands on {service}, each in a fresh microVM

  k5c run -- CMD...     push this folder, run CMD in it, get its output and exit code
  k5c logs ID           a run's output (--follow: until it ends)
  k5c get ID            one run
  k5c list              the account's newest runs
  k5c wait ID...        wait for runs to end
  k5c cancel ID         stop a run
  k5c usage             this month's runs, time and cost
  k5c whoami            the account, and what the token may do
  k5c version

Setup (the token is never an argument):
  export K5C_URL=https://…
  export K5C_TOKEN=k5c_…        or K5C_TOKEN_FILE=…, or ~/.config/k5c/token (chmod 600)

Examples:
  k5c run -- npm test
  k5c run --size l --timeout 1h -- cargo test
  k5c run --no-push --network none -- python3 -c 'print(1)'

Exit codes: the command's own (128+n for signal n); 124 it ran out of time; 137 out of
memory; 130 cancelled (Ctrl-C too); 125 a refusal, or a failure that isn't the command's.

k5c COMMAND --help has more.";

const RUN: &str = "\
k5c run [options] -- CMD...

Runs CMD in a fresh Linux microVM and deletes it at the end. The job's stdout and stderr
come back as they are; k5c's own lines go to stderr behind [k5c]. The last one:
  [k5c] exit 0 · 4m 12s · M · $0.0025 · r_00112233aabbccdd

  --size s|m|l|xl        2, 4, 8 or 16 CPUs with 4, 8, 16 or 32 GB (default m; xl only
                         with a token made for it)
  --timeout 30m          stop it after this long (90s, 30m, 1h30m; default 2h)
  --network public|none  default public
  --env K=V, --env K     a variable for it; K alone takes your value. Repeat for more
  --label TEXT           a name for k5c list
  --detach               print the run's id and leave it going (a run that was cancelled
                         or failed by then: no id, and its exit code)
  --json                 the last line is the run as JSON; with --detach, stdout is

What is pushed:
  In a git repository, from its top: the tracked files as they are now, and the untracked
  ones git doesn't ignore. CMD starts in the folder you're in. Outside git: this folder,
  less what .k5cignore names (.gitignore's rules).
  --push DIR             push from DIR instead of this folder
  --no-push              push nothing
  --cwd SUB              start in SUB, below the folder you push from
  --with-git             the .git folder too (its history, config and hooks)
  --push-secrets         also files that look like secrets (.env*, *.pem, id_rsa, …) and
                         aren't tracked by git; without it they stay here, with a line
                         that names them. k5c's own token file is never pushed
  Links go in as links. Nothing outside the folder is read. At most 2 GiB.

Ctrl-C cancels the run (exit 130); a second one leaves at once. If k5c itself is killed,
the run goes on: k5c logs ID --follow picks it up, k5c cancel ID stops it.

  k5c run -- npm test
  k5c run --size l --timeout 1h -- cargo test --workspace
  k5c run -- bash -c 'npm ci && npm test'
  ID=$(k5c run --detach --label nightly -- ./bench.sh); k5c logs $ID --follow";

const LOGS: &str = "\
k5c logs ID [--follow]

A run's output from its start: its stdout on stdout, its stderr on stderr, as they are.
--follow goes on until the run ends and exits with its code, as k5c run does.

  k5c logs r_00112233aabbccdd
  k5c logs r_00112233aabbccdd --follow";

const GET: &str = "\
k5c get ID [--json]

One run: its state, command, times and cost.

  k5c get r_00112233aabbccdd
  k5c get r_00112233aabbccdd --json | jq .exit_code";

const LIST: &str = "\
k5c list [--limit N] [--json]

The account's newest runs, newest first: 50 of them, or up to N (1000 at most). A line on
stderr says when there are others; with --json, .more does.

  k5c list
  k5c list --limit 200
  k5c list --json | jq -r '.runs[] | select(.state != \"ended\") | .id'";

const WAIT: &str = "\
k5c wait ID...

Waits until every run has ended, with a line for each on stderr. Exits with the first
code that isn't 0, in the order given.

  k5c wait r_00112233aabbccdd
  A=$(k5c run --detach -- make test); B=$(k5c run --detach -- make lint); k5c wait $A $B";

const CANCEL: &str = "\
k5c cancel ID

Stops a run. One that has already ended stays as it is.

  k5c cancel r_00112233aabbccdd";

const USAGE: &str = "\
k5c usage [--month YYYY-MM] [--json]

A month's runs, billed time by size, and cost (default: this month). The token needs the
usage scope.

  k5c usage
  k5c usage --month 2026-12 --json";

const WHOAMI: &str = "\
k5c whoami [--json]

The account, the token's id (never its secret), what it may do, and the limits.

  k5c whoami";

pub fn page(verb: &str) -> Option<&'static str> {
    Some(match verb {
        "run" => RUN,
        "logs" => LOGS,
        "get" => GET,
        "list" => LIST,
        "wait" => WAIT,
        "cancel" => CANCEL,
        "usage" => USAGE,
        "whoami" => WHOAMI,
        "version" => "k5c version\n\nThis program's version.",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_services_name_is_spelled_out_once() {
        let mut lines = Vec::new();
        for f in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src")).unwrap() {
            let text = std::fs::read_to_string(f.unwrap().path()).unwrap();
            lines.extend(text.lines().filter(|l| l.contains(SERVICE)).map(str::to_string));
        }
        assert_eq!(lines, [format!("pub const SERVICE: &str = \"{SERVICE}\";")]);
        assert!(all().contains(SERVICE) && !all().contains("{service}"));
    }
}
