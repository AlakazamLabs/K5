# Changelog

## 0.1.0 (unreleased)

First version.

- S4a: `RawOpen::purpose`, an optional `RawPurpose` (`raw_cli` or
  `sign_in`), so a host can tell the vendor's own app from its login
  command. Absent reads as the raw CLI (`RawOpen::purpose()`); an older
  reader ignores it. Adding the field is a minor change while 0.x.

- S8b (the identity brief): `OpenParams::identity_brief`, an optional
  `IdentityBrief` the driver sends in the protocol's own system-prompt slot
  (ACP `systemPrompt`, mode `append`), and only when the agent advertises
  the slot; otherwise `open` fails with `handshake_failed` and sends
  nothing. `IdentityBrief` is a plain string on the wire whose `Debug` and
  `Display` print its size only. `OpenParams` and `DriverProfile` now have
  hand-written `Debug` impls that print a command line as its program and
  argument count only (`ArgvSummary`, `OptArgvSummary`), since a command
  line may carry the brief. Adding the field is a minor change while 0.x.
- S8b: `DriverProfile::sign_in_argv`, the command an agent's
  terminal sign-in method runs under, so a sign-in command never carries
  what the protocol line does (the brief on the vendor's own flag).
  `SignInCommand`'s `Debug` prints its program, argument count and
  variable names only.

- Three additions, each with a default:
  `SessionInfo::models` (a list of `ModelInfo`, absent on the wire when
  empty); `DriverProfile::never_ask_argv` (the whole start command for
  never-ask mode, used instead of `OpenParams::argv`); `Driver::sign_in_command` (the agent's own terminal
  sign-in, `SignInCommand`; default `None`). The docs now say when a driver
  may answer an approval itself (never-ask mode only) and that `interrupt`
  resolves once the cancel is sent.

- `DriverProfile::cancel_grace`: how long a host waits after a cancel
  before it ends the vendor process (hosts default to 10 s).

- `Event`: `session`, `turn_started`, `turn_ended`, `item`, `session_item`,
  `item_delta`, `approval_asked`, `approval_closed`, `raw_open`,
  `raw_closed`, `error`. Whole objects for state; `item_delta` for large
  fields (message and reasoning text, tool input and output, command
  output, unified diffs). Approval `detail` is capped at 4 KiB
  (`cut_detail`, `detail_cut`); a tool call's `error` and a plan entry's
  `content` at 64 KiB (`cut_field`, `error_cut`, `content_cut`).
- `Item` and `ItemBody`: user and agent messages, reasoning, tool calls,
  file edits, plans, command output, binary output (type and size only).
- `ErrorKind`, a closed list; `Capabilities`; `Usage`; approval types with
  ACP's option kinds and typed answers.
- `Driver`: `open`, `new_session`, `resume` (loaded or resumed), `start_turn`
  (resolves on the agent's first evidence), `steer`, `interrupt`, `respond`,
  `set_model`, `snapshot`, `close`; `EventSink`; `DriverError`;
  `OpenParams` with its `DriverProfile` (failure patterns, extensions and
  the `no_response` timeout).
- `rust-version = "1.85"` is the stated minimum (the library itself needs
  1.75; the tests use `Waker::noop`, 1.85).
