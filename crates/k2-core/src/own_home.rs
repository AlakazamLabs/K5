//! What of the server's own folder is the server's, and what is an agent's or a
//! person's. The one list, for whatever takes a folder along.
//!
//! Where a workspace is the user's home, the server's own folder is also the
//! workspace's own: its agent's files, its wiki and its skills stand beside the
//! database, the logins and the logs. A clone takes the first and leaves the
//! second.
//!
//! **Whoever makes the server write a new file or folder at the top of its own
//! folder decides it here** ([`DECIDED`]); `own_home_tests.rs` is red until then:
//! it reads the sources for the names, and a real server's folder is asked, too
//! (`k2-daemon`, `it_sessions`). What isn't in the list was put there by a person
//! or an agent, and travels.

use std::path::{Path, PathBuf};

/// Whose a name at the top of the server's own folder is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Goes {
    /// The server's: its state, its secrets, other people's and agents' things,
    /// logs, caches. Never leaves with a workspace.
    Stays,
    /// An agent's or a person's: leaves with a workspace, as from any other.
    Travels,
    /// Both: [`stays`] looks one name further.
    Part,
}
use Goes::{Part, Stays, Travels};

/// Every name the server itself makes at the top of its own folder, and those a
/// workspace's own folder has that something of the server's shares.
pub const DECIDED: &[(&str, Goes)] = &[
    (".cli-install.lock", Stays),
    (".k2so.db.link-tmp", Stays),
    (".unification-0.37.0-done", Travels),
    ("PROJECT.md", Travels),
    ("agent", Travels),
    ("agent-isolation-layout.json", Stays),
    ("agent-kernel-checks-default.json", Stays),
    ("agent-kernel-checks.json", Stays),
    ("agent-launch-blocks.json", Stays),
    ("agent-runtime-choices.json", Stays),
    ("agent-starts.jsonl", Stays),
    ("agent-templates", Travels),
    ("agents", Part),
    ("app-state", Stays),
    ("apps", Stays),
    ("apps-auto-prepare.json", Stays),
    ("apps-engine-heal.json", Stays),
    ("apps-ready-offer.json", Stays),
    ("archive", Stays),
    ("auth-audit-scrub-0.46.20.done", Stays),
    ("auth-audit.jsonl", Stays),
    ("awareness", Stays),
    ("bin", Stays),
    ("board-held", Stays),
    ("board-stage", Stays),
    ("browser", Stays),
    ("cache", Stays),
    ("capability-signing.pem", Stays),
    ("certs", Stays),
    ("claude-auth-refresh.sh", Stays),
    ("cli-path-line-removed", Stays),
    ("client-event-faults.log", Stays),
    ("clone-tmp", Stays),
    ("clone-vault", Stays),
    ("compliance", Stays),
    ("compute", Stays),
    ("compute-ticket-keys.json", Stays),
    ("compute-ticket-used.json", Stays),
    ("connect-account.json", Stays),
    ("connect-hosts.json", Stays),
    ("connect-session-ends.json", Stays),
    ("connect-sessions.json", Stays),
    ("connect-tokens.json", Stays),
    ("connect-users.json", Stays),
    ("context", Travels),
    ("context-files-refused.json", Stays),
    ("daemon.lock", Stays),
    ("daemon.port", Stays),
    ("daemon.stderr.log", Stays),
    ("daemon.stdout.log", Stays),
    ("daemon.token", Stays),
    ("db", Part),
    ("db-quarantine", Stays),
    ("db-rename-blocked.json", Stays),
    ("db-renamed.json", Stays),
    ("db-secrets.json", Stays),
    ("db-switch-choice.json", Stays),
    ("db-switch-hold", Stays),
    ("desktop", Stays),
    ("desktop-audit.jsonl", Stays),
    ("desktop-permission.json", Stays),
    ("disk-guard-log.jsonl", Stays),
    ("disk-guard.json", Stays),
    ("disk-sweep-now", Stays),
    ("disk-watch.json", Stays),
    ("docs-blobs", Stays),
    ("docs.redb", Stays),
    ("downloads", Travels),
    ("edge-keys.json", Stays),
    ("email-notify", Stays),
    ("exports", Stays),
    ("external-agents", Stays),
    ("federation", Stays),
    ("federation-outbox", Stays),
    ("federation-peers.json", Stays),
    ("federation-seen.json", Stays),
    ("firewall.json", Stays),
    ("front443-passthrough.json", Stays),
    ("front443.json", Stays),
    ("frpc-voice.log", Stays),
    ("frpc-voice.pid", Stays),
    ("frpc-voice.toml", Stays),
    ("frpc.log", Stays),
    ("frpc.pid", Stays),
    ("frpc.toml", Stays),
    ("garden-access-on", Stays),
    ("git-made-repos", Stays),
    ("heartbeat-projects.txt", Stays),
    ("heartbeat.port", Stays),
    ("heartbeat.sh", Stays),
    ("heartbeat.token", Stays),
    ("heartbeats", Travels),
    ("hook-sessions.json", Stays),
    ("hooks", Stays),
    ("hostmail-filter.lock", Stays),
    ("jobs", Stays),
    ("k2-threads.redb", Stays),
    ("k2.db", Stays),
    ("k2so.db", Stays),
    ("keep-awake-lid.hold", Stays),
    ("llm-accounts", Stays),
    ("login-reset-links.json", Stays),
    ("logs", Stays),
    ("look-back", Stays),
    ("mail-outbound", Stays),
    ("mail-secrets.json", Stays),
    ("mail-sieve-flagged.json", Stays),
    ("mail-sieve-removed", Stays),
    ("marker-rules", Stays),
    ("menubar.stderr.log", Stays),
    ("menubar.stdout.log", Stays),
    ("models", Stays),
    ("owner-reset.sock", Stays),
    ("owner-token-hosts", Stays),
    ("pane-announced", Stays),
    ("pg-stale-notices.json", Stays),
    ("picked", Stays),
    ("postal-attempts.json", Stays),
    ("postal-inbound", Stays),
    ("postal-outbox", Stays),
    ("product-feedback.json", Stays),
    ("publish-env.json", Stays),
    ("publish-expose.json", Stays),
    ("publish-homes", Stays),
    ("publish-logs", Stays),
    ("r8-server-refs.json", Stays),
    ("resources-cache.json", Stays),
    ("run", Stays),
    ("run-sandboxed", Stays),
    ("sandbox-homes", Stays),
    ("sandbox-overlays", Stays),
    ("sandbox-sessions", Stays),
    ("sdk", Stays),
    ("seed-users.json", Stays),
    ("seeds", Stays),
    ("self-view-timing.log", Stays),
    ("session-archive", Stays),
    ("settings-file-modes-v1.done", Stays),
    ("settings.json", Stays),
    ("sew", Stays),
    ("sew-link.json", Stays),
    ("signin-device.key", Stays),
    ("signin-guard.json", Stays),
    ("sim", Travels),
    ("skills", Travels),
    ("skin", Stays),
    ("skin.db", Stays),
    ("stage", Stays),
    ("stores", Stays),
    // Only a build with the switch writes these two, or names them.
    #[cfg(any(k2_bridge_serve, k2_bridge_receive))]
    ("takeover-pending.json", Stays),
    #[cfg(any(k2_bridge_serve, k2_bridge_receive))]
    ("takeover.json", Stays),
    ("templates", Travels),
    ("test-root-etc", Stays),
    ("themes", Travels),
    ("thread-secrets", Stays),
    ("transfers", Stays),
    ("trash-out", Stays),
    ("tunnel-cert.pem", Stays),
    ("tunnel-client-ip.json", Stays),
    ("tunnel-https.port", Stays),
    ("tunnel-https.sticky-port", Stays),
    ("tunnel-ingress.sticky-port", Stays),
    ("tunnel-key.pem", Stays),
    ("tunnel-label.json", Stays),
    ("tunnel-names.json", Stays),
    ("tunnel-routes.json", Stays),
    ("tunnel-zone-certs", Stays),
    ("tunnel.json", Stays),
    ("unpaired.json", Stays),
    ("update", Stays),
    ("upload-parts", Stays),
    ("usage", Stays),
    ("vault", Stays),
    ("vault.sock", Stays),
    ("voice-device", Stays),
    ("voice-device-keys", Stays),
    ("webview-watchdog.log", Stays),
    ("whats-new.state", Stays),
    ("wiki", Travels),
    ("wiki-locations.json", Stays),
    ("wiki-public-chat", Stays),
    ("zen", Stays),
    ("zen-backups", Stays),
];

/// Does `name` stand beside the file or folder `known` under its name: a copy, a
/// side file, one that is being written (`.<name>.k2-tmp.…`,
/// [`crate::fs_atomic`])? A name without a dot is a folder's or a plain word, so
/// only the endings our own writers use count there.
fn beside(known: &str, name: &str) -> bool {
    let by = |name: &str| {
        name.strip_prefix(known).is_some_and(|rest| match known.contains('.') {
            true => rest.starts_with(['-', '.', '~']),
            false => [".tmp", ".k2-tmp", ".bak"].iter().any(|end| rest.starts_with(end)),
        })
    };
    by(name) || name.strip_prefix('.').is_some_and(by)
}

/// Whose is `name`, at the top of the server's own folder? `None`: nobody
/// decided it, so it isn't the server's. What stands [`beside`] a file of the
/// server's is as that file; upper and lower case are the same name.
pub fn decided(name: &str) -> Option<Goes> {
    let name = name.to_ascii_lowercase();
    DECIDED
        .iter()
        .find(|(known, _)| known.eq_ignore_ascii_case(&name))
        .or_else(|| DECIDED.iter().find(|(known, goes)| *goes == Stays && beside(&known.to_ascii_lowercase(), &name)))
        .map(|(_, goes)| *goes)
}

/// The server's records in its `db` folder, by how their names begin; beside them
/// a workspace keeps its dumps and migrations.
const DB_RECORDS: [&str; 6] = ["grants-moved-", "stale-grant-sweep-", "passwords-told-", "bind-roles-told-", "login-names-told-", "rights-told-"];

/// Is `rel` (a path in the server's own folder) the server's?
pub fn stays(rel: &Path) -> bool {
    let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase()).collect();
    let [top, inside @ ..] = &parts[..] else { return false };
    match (decided(top), inside) {
        (Some(Stays), _) => true,
        // A running agent's own corner goes by its id, and the server's records
        // are files; an agent's own files stand in folders with names.
        (Some(Part), [next, more @ ..]) if top == "agents" => uuid::Uuid::parse_str(next).is_ok() || more.is_empty(),
        (Some(Part), [next]) => DB_RECORDS.iter().any(|r| next.trim_start_matches('.').starts_with(r)),
        _ => false,
    }
}

/// Is `dir` a server's own folder: this one's (`here`, resolved), or another
/// one's that lies there under one of the names, with its database in it?
pub fn is_one(dir: &Path, here: Option<&Path>) -> bool {
    let named = || dir.file_name().is_some_and(|n| crate::paths::is_own_dir(&n.to_string_lossy()));
    let holds = |db: &str| std::fs::symlink_metadata(dir.join(db)).is_ok_and(|m| m.is_file());
    dunce::canonicalize(dir).is_ok_and(|d| here == Some(d.as_path())) || (named() && ["k2.db", "k2so.db"].into_iter().any(holds))
}

/// This server's own folder, where it really is.
pub fn here() -> Option<PathBuf> {
    crate::paths::k2_home_opt().and_then(|h| dunce::canonicalize(h).ok())
}

#[cfg(test)]
#[path = "own_home_tests.rs"]
mod tests;
