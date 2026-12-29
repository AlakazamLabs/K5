//! What a login may do ([`super`], `connect_users`): its role, who may act on
//! whom, and what is shared with a Voice & Chat only login.

use super::*;

/// Permission tier for a connect-user (K2SO #629). Strict hierarchy
/// `Owner > Admin > Member`. The local daemon-token holder (the host
/// machine's owner) is ALWAYS treated as `Owner` regardless of any stored
/// row — that authority lives in the token, not the file.
///
/// - **Owner**: add/remove/enable/disable ANY user + CHANGE ROLES + use
///   K2. Assignable to a connect-user.
/// - **Admin**: add/enable/disable users + use K2. CANNOT change roles;
///   CANNOT act on an Owner-role user.
/// - **Member**: connect + use K2 only. No user management. The DEFAULT
///   for existing rows (via `#[serde(default)]`) and newly added users.
///
/// **There is no Viewer.** The view-only tier was removed
/// (`prd-remove-viewer-role-v1.md`): anyone with a login is a trusted
/// operator, and limited access is what app passes (`k2skn_`) are for. A
/// stored `"viewer"` row loads as a DISABLED Member flagged `was_viewer`
/// (see [`ConnectUser`]'s deserializer and [`migrate_removed_viewers`]).
/// Every role parser refuses `"viewer"` with [`VIEWER_ROLE_REMOVED`].
///
/// **Voice & Chat only** (`voice_chat`, prd-voice-chat-only-members-v1,
/// 0.46.10) is the one narrow exception to "every login is a trusted
/// operator": a role BELOW Member that clears only the route table's
/// `VoiceChat` rows (voice rooms, its own account, and what the owner shares
/// with this login by id: agents' Threads, Gardens). Every Member row
/// refuses it (`route_policy::Floor::admits`).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Lowest tier — listed first so the derived `Ord` ranks
    /// `VoiceChat < Member < Admin < Owner`. VARIANT ORDER IS LOAD-BEARING
    /// for `derive(Ord)`; the `role_ordering_*` test pins it.
    VoiceChat,
    /// The default: existing stored rows (pre-#629) and new users.
    #[default]
    Member,
    Admin,
    Owner,
}

/// The error every role parser gives for the retired `"viewer"` string
/// (`k2 users add --role viewer`, `POST /cli/users/set-role`, the boot
/// seed-users file). The CLI and Settings show it as-is.
pub const VIEWER_ROLE_REMOVED: &str = concat!("the viewer role was removed: a login is owner, admin or member, or Voice & Chat only (voice_chat) for someone who should only use voice rooms. For other limited access, give the person an app pass instead (", cli_name!(), " app).");

impl Role {
    /// Parse a wire role string (`"owner"` | `"admin"` | `"member"`).
    /// Case-insensitive; `None` for anything else, including the retired
    /// `"viewer"`. Use [`Role::parse_wire`] when the caller needs the error.
    pub fn from_wire(s: &str) -> Option<Role> {
        Role::parse_wire(s).ok()
    }

    /// [`Role::from_wire`] with a caller-facing error: `"viewer"` gets
    /// [`VIEWER_ROLE_REMOVED`]; anything else unknown gets
    /// `invalid role '<s>' (expected owner|admin|member|voice_chat)`.
    pub fn parse_wire(s: &str) -> Result<Role, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "owner" => Ok(Role::Owner),
            "admin" => Ok(Role::Admin),
            "member" => Ok(Role::Member),
            // `voice-chat` is the CLI spelling people type; the wire and
            // the store say `voice_chat`.
            "voice_chat" | "voice-chat" => Ok(Role::VoiceChat),
            "viewer" => Err(VIEWER_ROLE_REMOVED.to_string()),
            _ => Err(format!(
                "invalid role '{}' (expected owner|admin|member|voice_chat)",
                s.trim()
            )),
        }
    }

    /// The canonical wire string for this role (snake_case, matches serde).
    pub fn as_wire(self) -> &'static str {
        match self {
            Role::Owner => "owner",
            Role::Admin => "admin",
            Role::Member => "member",
            Role::VoiceChat => "voice_chat",
        }
    }

    /// The person-facing label ("Voice & Chat only" for `voice_chat`).
    pub fn label(self) -> &'static str {
        match self {
            Role::Owner => "Owner",
            Role::Admin => "Admin",
            Role::Member => "Member",
            Role::VoiceChat => "Voice & Chat only",
        }
    }
}

/// Whether `role` may manage users at all (add/remove/enable/disable).
/// True for `Admin` and `Owner`; false for `Member`.
pub fn can_manage_users(role: Role) -> bool {
    matches!(role, Role::Admin | Role::Owner)
}

/// Whether `role` may CHANGE other users' roles. Owner only.
pub fn can_change_roles(role: Role) -> bool {
    matches!(role, Role::Owner)
}

/// Whether an actor of `actor` role may perform a management action
/// (remove/disable/etc.) on a target of `target` role.
///
/// - `Owner` can act on anyone (Owner/Admin/Member).
/// - `Admin` can act on `Admin`/`Member` but NOT on an `Owner`.
/// - `Member` can act on no one.
pub fn can_act_on(actor: Role, target: Role) -> bool {
    match actor {
        Role::Owner => true,
        Role::Admin => target != Role::Owner,
        Role::Member | Role::VoiceChat => false,
    }
}

/// Whether an actor of `actor` role may change a login from `from` to `to`
/// (prd-voice-chat-only-members-v1 §5.3, Q1, V8). The Owner changes any
/// role. An Admin changes a Member or Voice & Chat only login to Member,
/// Voice & Chat only or Admin (0.47.0); never an Owner, never an existing
/// Admin or Owner.
pub fn can_set_role(actor: Role, from: Role, to: Role) -> bool {
    match actor {
        Role::Owner => true,
        // 0.47.0: an Admin adds or makes Admins too, from a
        // Member or Voice & Chat only login; never an Owner, and never a
        // change to an existing Admin or Owner.
        Role::Admin => {
            matches!(from, Role::Member | Role::VoiceChat) && matches!(to, Role::Member | Role::VoiceChat | Role::Admin)
        }
        Role::Member | Role::VoiceChat => false,
    }
}

/// What the owner shares with one Voice & Chat only login
/// (prd-voice-chat-only-members-v1, the reviewer extension): agents (by
/// workspace project id) whose Thread this login may read and post in, and
/// Gardens (by id) it may view read-only on a phone. Ids only: the daemon
/// resolves them to today's address and name on every read, so a renamed
/// agent or Garden keeps its share and a removed one drops out. They act
/// only while the login's role is `voice_chat` (a Member already reaches
/// everything a share names, through the Member routes).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Shares {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gardens: Vec<String>,
    /// Data sources (by name) whose card view this login may read on a
    /// shared Garden (security review M5): every other source, `member`
    /// viewers included, is closed to Voice & Chat only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<String>,
    /// Shared agent id → the risks an owner or Admin accepted when they
    /// shared it anyway (`force`, re-review M2). Every shared post checks
    /// the agent again; a risk not on this list refuses the post.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub accepted_risks: std::collections::BTreeMap<String, Vec<String>>,
}

/// The most agents (and, separately, Gardens) one login may be shared.
pub const MAX_SHARES: usize = 16;

impl Shares {
    pub fn is_empty(&self) -> bool {
        self.agents.is_empty() && self.gardens.is_empty() && self.sources.is_empty()
    }

    /// Trimmed, sorted, deduplicated, blanks dropped; at most
    /// [`MAX_SHARES`] of each.
    pub fn normalized(mut self) -> Result<Shares, String> {
        for (what, list) in [("agents", &mut self.agents), ("gardens", &mut self.gardens), ("sources", &mut self.sources)] {
            let mut v: Vec<String> = list.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            v.sort();
            v.dedup();
            if v.len() > MAX_SHARES {
                return Err(format!("at most {MAX_SHARES} shared {what} per login"));
            }
            *list = v;
        }
        let agents = self.agents.clone();
        self.accepted_risks.retain(|id, risks| agents.contains(id) && !risks.is_empty());
        for risks in self.accepted_risks.values_mut() {
            risks.sort();
            risks.dedup();
        }
        Ok(self)
    }
}

/// One login, as a person's own look back needs it ([`crate::look_back`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginFact {
    pub id: String,
    pub username: String,
    pub role: Role,
    /// Turned off: still somebody who was here, but nobody's connection.
    pub disabled: bool,
    pub created_at: DateTime<Utc>,
}

/// Every login on this server, and how many were removed. Read only: a login
/// without an id yet has an empty one.
pub fn login_facts() -> Result<(Vec<LoginFact>, usize), String> {
    let store = load_store()?;
    let now = store
        .users
        .iter()
        .map(|u| LoginFact { id: u.id.clone(), username: u.username.clone(), role: u.role, disabled: u.disabled, created_at: u.created_at })
        .collect();
    Ok((now, store.retired_ids.len()))
}
