# k5-agent-proto

The agent-facing model for driving an AI coding agent's own CLI over its
machine protocol (ACP, Codex app-server, Claude's stream mode, ...): the
events a driver reports, the items they carry, a closed list of error kinds,
the capabilities an agent reports, and a std-only `Driver` trait.

The vendor's CLI stays the harness. A driver starts it in protocol mode,
sends turns, and reports what it says. It never calls a model and never owns
a tool.

- **Whole objects for state, deltas for large text.** Each `item`,
  `session`, turn and approval event carries the whole current object under
  a stable id, so a replay is safe. A text field that streams travels as
  `item_delta` events, and its item carries the field empty with
  its `streamed` flag set and its true `size`. Approval `detail` is capped at 4 KiB.
- **A turn id is unique within its host session**, across every pane run
  of it (a restart or a takeover never reuses one): the host keys a turn,
  and its usage, by it.
- **No I/O, no async runtime.** Dependencies: `serde` and `serde_json`.
  `Driver` methods return plain `Send` futures.
- **On the wire**, data-carrying enums are tagged with `kind` in snake_case.
  Unknown fields are ignored; an unknown `kind` is an error for that one
  value, so decode batches element by element.

## Example

```rust
use k5_agent_proto::{Event, EventSink, ItemBody};

/// Prints what an agent writes, and how each turn ends.
struct Printer;

impl EventSink for Printer {
    fn emit(&mut self, event: Event) {
        match event {
            Event::Item(turn_item) => {
                if let ItemBody::AgentMessage(msg) = &turn_item.item.body {
                    println!("{}: {}", turn_item.turn_id, msg.text);
                }
            }
            Event::TurnEnded(end) => println!("{} ended: {:?}", end.turn_id, end.outcome),
            Event::Error(err) => eprintln!("{}: {}", err.error_kind, err.message),
            // `Event` grows; ignore what this program doesn't know.
            _ => {}
        }
    }
}

let json = r#"{"kind":"turn_ended","turn_id":"turn-1","outcome":"ok","outcome_source":"protocol"}"#;
let event: Event = serde_json::from_str(json).unwrap();
Printer.emit(event);
```

## Versioning

0.x semver for the Rust API:

- `Event`, `ItemBody`, `ErrorKind` and `ItemDeltaField` are
  `#[non_exhaustive]`: a new variant is a minor release, and a `match` needs a
  `_` arm.
- Structs are exhaustive while 0.x, so you can build them with struct
  literals. **Adding a field is a minor release while 0.x.**
- The small state sets (`ItemStatus`, `TurnOutcome`, `OutcomeSource`,
  `Answerer`, `ApprovalMode`) are exhaustive; changing one is a breaking
  release.
- A `Driver` method added later gets a default body that returns the
  matching `*_unsupported` error.

## Licence

MIT OR Apache-2.0, at your option (`LICENSE-MIT`, `LICENSE-APACHE`). The
adapter interface's shape and the whole-object event model are re-expressed
from T3 Code (MIT); see `NOTICE`.
