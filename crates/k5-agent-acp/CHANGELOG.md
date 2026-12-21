# Changelog

## 0.1.0 (unreleased)

First version.

- `AcpDriver`: a `k5_agent_proto::Driver` for ACP agents over stdio, on
  `agent-client-protocol = "=5.5.1"` (protocol version 1). The driver
  spawns the CLI itself (working directory, variables removed and set, its
  own process group) and hands the crate the pipes.
- Acceptance on agent evidence only; a deadline on every request but the
  prompt (`Deadlines`); never `authenticate`; the agent's terminal sign-in
  method as `sign_in_command`; resume, else load with its replay unreported;
  never-ask answers only in never-ask mode, logged; no file system and no
  terminal offered to the agent; the raw `initialize` reply never kept.
- Two `_meta` extension fields, read only when the profile allows them
  and bounded as untrusted input: `META_MODEL_STATE` (a model list) and
  `META_AGENT_VERSION` (a version).
- `rust-version = "1.88"` (agent-client-protocol's minimum).
- The identity brief goes in ACP's `systemPrompt` slot (mode `append`, one
  text block) on `session/new`, `session/load` and `session/resume`, when
  `OpenParams::identity_brief` is set and the agent's `initialize` reply
  advertises `sessionCapabilities.systemPrompt`. Set but not advertised:
  `open` fails with `handshake_failed` before any session is asked for.
  The error names the slot, never the brief. An agent's terminal sign-in
  method runs under `DriverProfile::sign_in_argv` when the profile gives
  one, so a protocol line carrying the brief never becomes a sign-in line.
