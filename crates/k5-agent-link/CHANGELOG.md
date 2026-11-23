# Changelog

`k5-agent-link` is internal (never published). This file records each
contract version, the version a pane and the daemon say in hello
(`CONTRACT_VERSION`).

## Contract 3 (S4a)

- `raw_open` carries an optional `purpose` (`raw_cli` or `sign_in`,
  `k5_agent_proto::RawPurpose`). Absent reads as the raw CLI, so an older
  pane's event parses the same way.
- `Command::Withdraw { delivery_id }`: drop a message held for a turn's
  end and never started (the daemon's 7-day ceiling); the held message is
  refused with `WITHDRAWN_REASON`. Never sent to a pane below 3.
- `RAW_OPEN_REASON` and the new `SIGN_IN_REASON` live here, shared by the
  pane and the daemon (the string of the first is unchanged).
- A pane at 3 holds messages through sign-in and acks nothing; it never
  refuses one with `RAW_OPEN_REASON` while signing in. The daemon types a
  message refused with that reason only for a pane at 3 or later
  (`RAW_PURPOSE_SINCE`). A pane below 3 is asked to restart after its turn
  (`restart_requested`), as for every older pane.

## Contract 2 (S8b)

- `LaunchSpec::identity_brief`: the identity brief for the protocol's own
  system-prompt slot (route a). Serde default; never printed by `Debug`.
- `ProfileRules::sign_in_argv`: the command an agent's terminal sign-in
  method runs under, set when the protocol lines carry the brief on the
  vendor's flag (route c).
- `LaunchSpec::needs_contract` says which version a stored launch needs.
  The daemon refuses the hello of a pane below it (403 `ended`, message
  `pane_too_old: …`) and ends the session `pane_too_old`; it never clamps
  such a launch to version 1. A launch with neither field still serves a
  version 1 pane, with `restart_requested`.
- `LaunchSpec::for_contract`: a pane drops every field newer than the
  version the daemon answered with.
- `LaunchSpec` and `ProfileRules` print command lines as program and
  argument count only.

## Contract 1

The first version: hello, events, commands and acks over the session
socket, the claim and the link secret (S0.5, S1).
