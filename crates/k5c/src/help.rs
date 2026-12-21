//! The help pages, with commands an agent can copy.

pub const ALL: &str = "\
k5c: run commands on the K5 Compute service, each in a fresh microVM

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

Exit codes: the command's own (128+n for signal n); 124 it ran out of time; 137 out of
memory; 130 cancelled (Ctrl-C too); 125 a refusal, or a failure that isn't the command's.

k5c COMMAND --help has more.";

const LOGS: &str = "\
k5c logs ID [--follow]

A run's output from its start: its stdout on stdout, its stderr on stderr, as they are.
--follow goes on until the run ends and exits with its code, as the command did.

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
