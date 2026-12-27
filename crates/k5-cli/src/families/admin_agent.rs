//! `k5 admin-agent ...`, the K5 Admin Agent family (`cli/src/admin-agent.sh`,
//! `cmd_admin_agent`): the shell CLI answers every form for now.
//!
//! The shell family is hidden from whoever it isn't for: every form then
//! prints what an unknown command prints (`Unknown command: admin-agent`
//! and the help). In a session, `GET /cli/admin-agent/me` with the passport
//! says whose it is: an agent that is an admin agent now, or a person's own
//! tab. Outside one (a person), it shows while `/boot-status` lists
//! `admin-agents-v1`, and `beta` also when `GET /cli/admin-agent/beta`
//! answers 200, and `history` and `undo` also while it lists only
//! `admin-agent-history-v1` (the switch went off). Its verbs are the
//! people's (`beta`, `on`, `off`, `setup`, `list`, `questions`, `history`,
//! `undo`, `release`, `limits` and `policy` with a workspace) and the admin
//! agent's own (`agents`, `show`, `set`, `pause`, `resume`, `hire`,
//! `retire`, `refresh`, `connect`, `disconnect`, `cards`, `answer`,
//! `records`, `limits`, `policy`, `policy propose`).
//!
//! Its native port is pending: its forms are on the named allowance
//! (`tests/data/native_port_allowance.tsv`, due: native port) until each
//! is native here. Making it native edits only this module and its tests:
//! the probes above first, as the shell makes them, then the verbs as `_compute_send`/`_compute_split` send
//! them (`super::app::call`, as [`super::compliance`] does), and the
//! owner check's second send (`_admin_agent_send_checked`,
//! [`crate::confirm`]).
//!
//! `k5 study admin-agent` is the shell's too: the topic exists only inside
//! a K2 session that sees the commands (`_admin_agent_study_on`), and its
//! page, `cli/text/study/_admin-agent.txt`, is no topic the binary prints
//! ([`crate::pages`] hands an unknown topic to the shell).

crate::route::shell_family!(&["admin-agent"]);
