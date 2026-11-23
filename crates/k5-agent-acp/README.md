# k5-agent-acp

A [`k5-agent-proto`](../k5-agent-proto) `Driver` for AI coding agents that
speak the [Agent Client Protocol](https://agentclientprotocol.com) (ACP)
over stdio, on the official `agent-client-protocol` crate.

The vendor's CLI stays the harness: its model calls, its tools and its
sign-in are its own. This driver starts it in protocol mode, sends turns,
and reports what it says as whole-object events and streaming deltas.

- **Accepted means evidence.** `start_turn` resolves on the agent's first
  message, thought, tool call or plan for the prompt (or its result), never
  on bytes written, and before the turn ends.
- **Every request has a deadline** but the prompt, whose reply comes at the
  turn's end.
- **Never `authenticate`.** A refused `session/new` (`-32000`) is
  `sign_in_required`; the agent's own terminal sign-in method, when it lists
  one, is offered as `sign_in_command`.
- **No file system and no terminal** are offered to the agent; such
  requests are refused and logged.
- **Approvals** are answered by the driver only in never-ask mode, and each
  such answer is logged and reported.

## Example

```rust,no_run
use k5_agent_acp::AcpDriver;
use k5_agent_proto::{ApprovalMode, Driver, DriverProfile, Event, EventSink, OpenParams};

struct Print;
impl EventSink for Print {
    fn emit(&mut self, e: Event) {
        println!("{}", serde_json::to_string(&e).unwrap());
    }
}

fn main() -> Result<(), k5_agent_proto::DriverError> {
    async_io::block_on(async {
        let mut d = AcpDriver::new("example");
        d.open(
            OpenParams {
                argv: vec!["example-agent".into(), "acp".into()],
                cwd: "/tmp".into(),
                env_remove: vec![],
                env_set: vec![],
                approval_mode: ApprovalMode::Ask,
                model: None,
                profile: DriverProfile::default(),
                identity_brief: None,
            },
            Box::new(Print),
        )
        .await?;
        d.new_session().await?;
        let turn = d.start_turn("Say hello".into(), None).await?;
        println!("accepted as {turn}");
        d.close().await
    })
}
```

## Licence

MIT OR Apache-2.0. It depends on `agent-client-protocol` (Apache-2.0); see
`NOTICE`.
