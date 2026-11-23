# Changelog

## 0.1.0 (unreleased)

First version.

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
