# k5c

The command line for the K5 Compute service: it pushes a folder, runs a command in a fresh
microVM, and gives back its output and exit code.

```bash
export K5C_URL=https://…            # the service's address
export K5C_TOKEN=k5c_…              # or K5C_TOKEN_FILE, or ~/.config/k5c/token (chmod 600)
k5c run -- npm test
k5c run --size l --timeout 1h -- cargo test
```

`k5c --help` lists the commands, and `k5c COMMAND --help` has examples for each.

- **Output.** The job's stdout and stderr come through byte for byte. k5c's own lines go to
  stderr behind `[k5c]`, and wait for the end of a line of the job's (up to 64 KiB of them,
  then the job's line is ended for them). If the job's last stderr line has no newline, k5c
  adds one before its own last line. Nothing k5c says holds a token: the configured one, or
  anything shaped like one (`k5c_<id>_<secret>`).
- **Exit codes.** The command's own (128+n for signal n); 124 out of time; 137 out of memory;
  130 cancelled, by Ctrl-C or otherwise; 125 a refusal, a wrong option, or a run that failed:
  on the service's side (never billed) or in the VM (billed like any other end).
- **What is pushed.** In a git repository, its tracked files and the untracked ones git doesn't
  ignore, from its top. Elsewhere, the folder less what `.k5cignore` names. Files that look like
  secrets and aren't tracked stay here unless you pass `--push-secrets`. k5c's own token (its
  token file, a link to it, a copy of it) is never pushed. Links aren't followed.
- **A broken connection** goes on from the last offset. A request for a run that may have
  arrived is never sent twice. A push the service refuses for now (`source_quota`, `no_space`,
  `closed`, `rate`) is sent again for up to 10 minutes. A stream that pings and hangs up
  without moving on, or whose offset goes back, is given up.
- **The token file** (`K5C_TOKEN_FILE`, or `~/.config/k5c/token`) is used only when it's a
  regular file of yours that no one else can read (`chmod 600`; on Windows, owner-only).
- **Ctrl-C** cancels the run; a second one leaves at once. Any other end of k5c leaves the run
  going.

It talks to `https://` only, or to this computer (`http://127.0.0.1:…`, `unix:/path`), follows
no redirect, and uses no proxy.

## Code

| File | What |
|---|---|
| `src/main.rs`, `args.rs`, `help.rs` | the verbs, their options and help |
| `src/run.rs`, `interrupt.rs` | a run from start to end, and Ctrl-C |
| `src/push.rs` | what is pushed, and the tar |
| `src/api.rs`, `http.rs` | the API's calls and refusals, and the HTTP/1.1 client |
| `src/config.rs`, `out.rs` | address and token, and what is shown |

`tests/client.rs` drives the program against a small service of its own, which answers as
the real one does (`tests/fake`). `cargo test -p k5c` runs it on Linux, macOS and Windows; a
test that needs Unix (a pseudo-terminal, links, modes) says so.
