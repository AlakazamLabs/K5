# Changelog

## 0.1.0 (unreleased)

First version.

- `Event`: `session`, `turn_started`, `turn_ended`, `item`, `session_item`,
  `item_delta`, `approval_asked`, `approval_closed`, `raw_open`,
  `raw_closed`, `error`, `gap`. Whole objects for state; `item_delta` for
  streaming text.
- `Item` and `ItemBody`: user and agent messages, reasoning, tool calls,
  file edits, plans, command output, binary output (type and size only).
- `ErrorKind`, a closed list; `Capabilities`; `Usage`; approval types with
  ACP's option kinds and typed answers.
- `Driver`: `open`, `new_session`, `resume` (loaded or resumed), `start_turn`
  (resolves on the agent's first evidence), `steer`, `interrupt`, `respond`,
  `set_model`, `snapshot`, `close`; `EventSink`; `DriverError`;
  `OpenParams`.
