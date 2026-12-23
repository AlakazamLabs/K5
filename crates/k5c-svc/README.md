# k5c-svc

The K5 Compute service on one host: an HTTP API that runs commands in
microVMs. It signs a one-use grant for each VM and asks root's executor
(`k2-node admin`, with a ready `[microvm]` section) to start it. It has no
root itself.

## Run it

As the node user of root's executor (the only user its socket accepts):

    k5c-svc serve --config /etc/k5c/k5c.toml

It listens on loopback or a Unix socket only; TLS ends in front of it. A new
service starts **closed**: run `k5c-svc admin --config … open` once.

    listen = "127.0.0.1:8787"              # or "unix:/run/k5c/k5c.sock"
    data_dir = "/var/lib/k5c"
    executor_socket = "/run/k2-node-admin.sock"
    host_id = "…"                          # root's [microvm] host
    grant_key_file = "/etc/k5c/grant.pem"
    grant_kid = "…"                        # the kid root pinned for that key
    pepper_file = "/etc/k5c/pepper"
    image = "2026.12.17-1"

    [capacity]                             # for all VMs together
    mem_mib = 225280                       # never oversold
    vcpus = 96                             # CPU threads
    cpu_oversub = 2
    vm_overhead_mib = 128                  # only for a root whose Ready doesn't say each size's memory: its mem_overhead_mib
    max_vms = 32                           # root's [microvm] max_vms (its default)
    max_xl = 4                             # XL VMs at once (0-16384; 0: none)

    [limits]                               # the defaults
    running = 7                            # VMs at once, per account
    queued = 50                            # runs waiting, per account
    requests_per_min = 600                 # per account
    source_bytes = 2147483648              # per run
    log_bytes = 67108864
    source_disk_bytes = 68719476736        # all sources on disk at once (64 GiB)
    source_disk_per_account = 17179869184  # one account's part of it (16 GiB)
    log_disk_bytes = 137438953472          # all logs on disk at once (128 GiB)
    log_disk_per_account = 17179869184     # one account's part of it (16 GiB)
    min_free_bytes = 68719476736           # kept free on data_dir's disk (64 GiB)
    keep_hours = 24                        # logs, after a run's end
    keep_run_days = 30                     # run records, after a run's end (1-3650)
    keep_runs = 10000                      # ended runs' records per account, the newest (1-1000000)
    max_connections = 256
    streams_per_account = 16               # log streams and uploads at once, per account
    connections_per_account = 32           # connections at once, per account

    [prices]                               # micro-dollars per hour
    s = 0
    m = 0
    l = 0
    # xl = 0                               # always twice l; another value is refused

The proxy in front should limit connections and requests by address: a
connection that never shows a good token counts only toward
`max_connections` (at most 15 s without a whole request head), and at most 8
tokens are checked at once.

## Files

| File | Rule |
|---|---|
| the config | root's or the service user's; nobody else may write it |
| `grant_key_file` | the service user's, mode 600: a P-256 key, PKCS#8 PEM. Root pins its public half under `[[microvm.grant_keys]]` |
| `pepper_file` | the service user's, mode 600: `openssl rand -hex 32`. Changing it ends every token |
| `data_dir` | the service user's, mode 700; made if missing. Holds the database (`k5c.sqlite`), sources, logs and the kill switch (`switch`) |

The ledger is in the database: back it up.

## Billing

A run is billed from its guest's Ready to its end: whole seconds, rounded
up, at least 60, at most its `timeout_secs`, at its size's price. A run
whose guest never got Ready costs nothing. **Billing never depends on the
guest's help**: user code runs as root in the VM, so it can end its VM any
way it likes, and every way after Ready is billed. **A run that has had its
whole time limit is billed for it as its `timeout`, whoever ends it then**:
the service, root's own time limit, the host, `close --now` or a restart.
What is free below is free only before that.

| How it ended | `outcome` / `reason` | Billed |
|---|---|---|
| The command's own exit, signal or OOM, as the guest reports it | `exit`, `oom`, `timeout` | yes |
| The time limit | `timeout` | yes |
| Cancelled by the client | `cancelled` / `cancelled` | yes, if it was Ready |
| The VM ended without an exit: it powered off or rebooted, its PID 1 died, its stream closed | `failed` / `guest_lost` | yes, if it was Ready |
| The VM's process on the host was killed for memory | `failed` / `vm_out_of_memory` | yes, if it was Ready |
| The VM's process on the host failed or crashed | `failed` / `vm_crashed` | yes, if it was Ready |
| The guest's stream broke the protocol (root's frame worker checks it first and ends it, so this mostly shows as `guest_lost`) | `failed` / `guest_protocol` | yes, if it was Ready |
| Output past the protocol's cap (256 MiB) | `failed` / `output_too_big` | yes, if it was Ready |
| The guest gave up (`Fail`), e.g. a source that isn't a tar | `failed` / the guest's code, e.g. `source_bad` (`guest_fail` if it is one of the service's own reasons) | yes, if it was Ready |
| Root refused the start | `failed` / `vm_start_failed` | no (never Ready) |
| No Ready in time | `failed` / `no_boot` | no (never Ready) |
| The host ended the VM after its Ready: it was killed or stopped on the host, reached root's own time limit, or is gone | `failed` / `host_fault` | **no: the host's** |
| `close --now` | `failed` / `service_closed` | **no: ours** |
| The service restarted (or crashed) | `failed` / `service_restarted` | **no: ours** |
| The service failed (a database write, a thread, a file of ours, the job's source on our disk) | `failed` / `internal` | **no: ours** |

After a Ready only the last four are free, and the guest can't bring any of
them about, nor give one as its own reason.

**`host_fault`** is root's word. When a VM's stream ends without a word from
the guest, the service asks root how the VM's unit ended, before it stops
the VM, and calls it the host's only if

- the unit reached root's time limit, was killed by SIGKILL or SIGTERM, is
  being stopped with the VM's process still running, or is gone and root
  kept no end of it: none of these is in a guest's hands;
- and root answered within 2.5 s of when the stream was last seen open.
  Root stops a VM 3 s after its stream ended, and that stop can leave the
  same signs; a guest gets it by closing its stream and staying up.

A stop that comes after the VM's stream has ended (a cancel, the time limit,
`close --now`) didn't end the run, so it doesn't decide the bill: how the VM
ended does. If root couldn't say, the run is billed as `guest_lost`, except
under `close --now`, which is the service's own doing: then it is free, as
`service_closed`.

Two ends that may be the host's are billed, because a guest can work toward
them: `vm_out_of_memory` (the guest fills its memory and drives what the
VM's process uses beside it; the unit doesn't say whether that limit or the
whole host ran out) and `vm_crashed` (a guest can make the VM's process give
up). So is a VM whose frame worker alone failed, and one root couldn't be
asked about in time. The service's log has the unit's result for each: make
it good by hand if it was the host. The spend cap (`--cap-microusd`)
counts every open run of the token at its full time limit, so it holds
whatever a guest does: no run can cost more than it reserved.

## What is kept

Everything below is in `data_dir` unless it says otherwise. Times count from
the run's end. A sweep every 60 s deletes what is old.

| What | Holds | Kept |
|---|---|---|
| Source (`src/<run>.tar`) | the uploaded archive | until its VM has it (deleted as the send begins), or the run's end, whichever comes first |
| Output log (`logs/<run>`) | the run's stdout and stderr, up to `log_bytes` | `keep_hours` (24 h), or until room is needed: see the logs' disk budget; zero retention: see below |
| Run record (database, `runs`) | run id, account, token id, argv, label, size, network, time limit, state, outcome, exit code or signal, reason and message, times, price, billed seconds and cost, root's names for its VM | `keep_run_days` (30 days), and at most an account's `keep_runs` newest (10000); then the run is not found (404), like one that never was |
| Ledger (database, `ledger`) | per run: run id, account, token id, size, price, start and end time, month, time run, billed seconds, cost, outcome and reason. No argv, label or output | never deleted by the service (append-only): billing and tax decide, outside it |
| Accounts and tokens (database) | account id, issuer and its user id, held, zero retention; per token its id, a keyed hash of the secret, scopes, expiry, cap, largest size, revoked | until removed by hand; there is no delete command |
| A half upload (`src/<run>.part`) | an upload in progress | deleted when the upload ends or fails |

At a start, and at every sweep, any file in `src/` whose run isn't open is
deleted.

**The sources' disk budget.** Sources on disk, uploads going on included,
hold at most `source_disk_bytes` in all and `source_disk_per_account` for one
account; an upload past either is refused (`no_space`, 503, or
`source_quota`, 429, both with `retry_after_secs`), up front when its
`Content-Length` says so, else at the byte that passes. Below
`min_free_bytes` free on `data_dir`'s file system no run and no upload is
taken (`no_space`), and no log grows.

**The logs' disk budget.** Logs hold at most `log_disk_bytes` in all and
`log_disk_per_account` for one account. When a run's log needs room, old
logs of ended runs go before their `keep_hours`: past its own share, the
account's oldest; past the whole budget, the oldest of the account whose
logs hold the most. A deleted log reads as empty; the run's record stays. No
log grows into `min_free_bytes` either; then only the run's own account's
old logs go, and only if that is enough. With nothing left to delete the
run goes on, its log says at once that output isn't kept from there, and its
end counts what wasn't. A run that hasn't ended never loses its log.

**The defaults** suit a 1.8 TB data disk shared with the VMs: a VM's disk is
5 GB for each GB of its memory, so 220 GB of memory for VMs is at most
1.1 TB of their disks; sources (64 GiB), logs (128 GiB) and the floor
(64 GiB) are 0.28 TB more. On a smaller disk set all of them.

**The database's size.** A run's argv is at most 32 KiB as JSON, and an
account keeps its `keep_runs` newest ended runs, so one account's records
hold at most about 330 MiB, whatever its runs cost (a run cancelled before
it starts costs nothing). The space of deleted records goes back to the file
system at the next sweep. A database from before version 3 is rewritten
once at the service's start for that (it needs its own size in free space;
if that fails, the service runs on and tries again at its next start).

**Zero retention** (`account set ACCOUNT --zero-retention on`): the log
(and a source still there) of that account's runs are deleted as soon as a follower
(`logs?follow=1`) has been sent the log to its end, and at most 10 minutes
after the run's end. The run record and the ledger are kept as above.
"Sent" means handed to the connection: a client that drops at that moment
can't fetch the log again.

**Never stored:** a run's env (memory only, so a restart ends every open
run), a token's secret (only its keyed hash), request bodies other than the
source, and anything inside the VM: root deletes the VM and its disks when
the run's VM is released.

**The service's own log** (stderr, so journald on the host): one line per
request (route, status, token id, run id) and one per step of a run (start,
end, release). Never a token, an env value, argv, source or output. How
long it is kept is the host's journald setting, not the service's: set 30
days when you install it.

## Admin commands

Run them as the service's user, with the service running or not.

    k5c-svc admin --config F account add --issuer k5.dev --id USER
    k5c-svc admin --config F account hold|unhold ACCOUNT
    k5c-svc admin --config F account set ACCOUNT --zero-retention on|off
    k5c-svc admin --config F account list
    k5c-svc admin --config F token mint --account ACCOUNT [--scopes run,read,usage]
            [--expires-days N|never] [--cap-microusd N] [--max-size s|m|l|xl]
    k5c-svc admin --config F token list
    k5c-svc admin --config F token revoke TOKEN_ID
    k5c-svc admin --config F close [--now]
    k5c-svc admin --config F open
    k5c-svc admin --config F status
    k5c-svc admin --config F usage [--month 2026-12]

- `token mint` prints the token once; only its HMAC is stored. Its largest
  size is `l` unless `--max-size` says otherwise: XL needs `--max-size xl`.
- A run whose token is revoked or expires while it waits never starts: it
  ends as `cancelled` (`token_bad`). One that runs goes on. The token's
  open log streams end within a minute.
- An upload under way ends within about half a minute of its token being
  revoked or expiring, its account being held, or a `close`; its run still
  waits for a source.
- `close` and `open` need no working database, and work on a full disk.
- `close` refuses new runs and holds the queue; running VMs go on. `close
  --now` also stops every VM; those runs end as `failed` and cost nothing
  (see "Billing" for one that had its whole time limit already).
  Both last over a restart. If the switch can't be read, the service is
  closed.
- Never more VMs at once than `max_vms`; root's Ready doesn't say its own, so
  keep the two the same. If root still refuses a start for want of a seat
  (`vm_host_full`), the run goes back to the front of its line, not failed,
  and nothing starts until a VM is released or 2 s have passed. Then runs ask
  root one at a time until it takes one, in the order they were first taken.
- XL is offered only while root's Ready lists it (root lists it once its XL
  scratch template is there). Never more XL VMs at once than `max_xl`; an XL
  run waiting for one of those seats keeps its place, and runs of the smaller
  sizes start past it. Each XL still needs its memory.
- A restart ends every open run as `failed` (`service_restarted`), queued ones
  too: a run's env is never written to disk. One that had its whole time limit
  ends as its `timeout`.
