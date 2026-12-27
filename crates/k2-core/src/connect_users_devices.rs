//! The device half of [`super`] (`connect_users`): the Devices list, and a
//! watch paired through a phone (pair.child.v1, 0.47.7): its session, its
//! record rule and how it ends with its phone. A child module, so it reads
//! the session store's private records; every change still goes through the
//! parent's one locked update.

use super::*;

/// One live device session, for its person and the owner. Never a secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceSessionView {
    /// The session's id (what revoke takes).
    pub id: String,
    pub username: String,
    /// The install id the phone sent when it paired.
    pub device_id: String,
    pub name: String,
    pub created_at: String,
    /// When it ends unless the phone uses it again.
    pub expires_at: String,
    /// When it ends however much it is used (180 days from pairing).
    pub max_expires_at: String,
    /// Who made the pairing code (`owner-token` / `user:<name>`).
    pub paired_by: Option<String>,
    /// 0.46.20: paired with a person's own check (the login's own pairing,
    /// or the owner token after this computer's own user check). `false`:
    /// Home chat, calls and remote desktop refuse this phone until it is
    /// paired again from the person's own sign-in, or the owner keeps it.
    pub paired_with_presence: bool,
    /// 0.46.20: kept automatically at the update (the owner's own phone
    /// paired from the owner token before the check existed).
    pub grandfathered: bool,
    /// About when the phone last used its sign-in (its sliding expiry less
    /// [`DEVICE_SESSION_TTL_DAYS`]; the expiry moves at most once a day, so
    /// this is within a day).
    pub last_used_at: String,
    /// pair.child.v1 (0.47.7): `phone` or `watch`.
    pub kind: String,
    /// pair.child.v1: a watch's phone (that phone's session id); `None` for
    /// a phone.
    pub parent_id: Option<String>,
    /// pair.child.v1: how the phone said it vouched for a watch
    /// (`biometric`, `passcode`, `paired_watch`); `None` for a phone.
    pub attest: Option<String>,
}

/// Live device sessions: one person's (`Some(username)`) or everyone's.
/// Read-only; a record whose user is gone, disabled or on another epoch is
/// not live and is left out.
pub fn device_sessions(username: Option<&str>) -> Result<Vec<DeviceSessionView>, String> {
    let want = match username {
        Some(u) => Some(normalize_username(u)?),
        None => None,
    };
    let store = load_sessions()?;
    let now = Utc::now();
    let mut states: HashMap<String, Option<LoginNow>> = HashMap::new();
    let mut live = |rec: &SessionRecord| {
        if rec.expires_at <= now {
            return false;
        }
        let state = states
            .entry(rec.username.clone())
            .or_insert_with(|| login_now(&rec.username));
        state.as_ref().is_some_and(|l| l.holds(rec))
    };
    // pair.child.v1 (D13): the phones that are live, so a watch whose phone
    // isn't is left out.
    let live_phones: std::collections::HashSet<String> = store
        .sessions
        .iter()
        .filter(|r| r.device.as_ref().is_some_and(|d| !d.is_child()))
        .filter(|r| live(r))
        .map(|r| r.session_id.clone())
        .collect();
    let mut out = Vec::new();
    for rec in &store.sessions {
        let Some(dev) = rec.device.as_ref() else { continue };
        if want.as_ref().is_some_and(|w| *w != rec.username) {
            continue;
        }
        let ok = if dev.is_child() {
            dev.parent.as_ref().is_some_and(|p| live_phones.contains(p)) && live(rec)
        } else {
            live_phones.contains(&rec.session_id)
        };
        if !ok {
            continue;
        }
        out.push(DeviceSessionView {
            id: rec.session_id.clone(),
            username: rec.username.clone(),
            device_id: dev.id.clone(),
            name: dev.name.clone(),
            created_at: rec.created_at.to_rfc3339(),
            expires_at: rec.expires_at.to_rfc3339(),
            max_expires_at: device_cap(rec).to_rfc3339(),
            paired_by: dev.paired_by.clone(),
            paired_with_presence: dev.with_presence(),
            grandfathered: dev.grandfathered,
            last_used_at: (rec.expires_at - Duration::days(DEVICE_SESSION_TTL_DAYS)).max(rec.created_at).to_rfc3339(),
            kind: dev.kind_wire().to_string(),
            parent_id: dev.parent.clone().filter(|_| dev.is_child()),
            attest: dev.attest.clone().filter(|_| dev.is_child()),
        });
    }
    Ok(order_devices(out))
}

/// [`device_sessions`] without the watches: the paired phones only (the
/// approver keys, first-run counts and anything else about phones).
pub fn phone_sessions(username: Option<&str>) -> Result<Vec<DeviceSessionView>, String> {
    device_sessions(username).map(|v| v.into_iter().filter(|d| d.parent_id.is_none()).collect())
}

/// Is `device_id` a paired phone's own id (any login's)? A watch's install
/// id never is ([`ChildSessionError::DeviceIdTaken`]).
pub fn is_phone_device_id(device_id: &str) -> bool {
    load_sessions().is_ok_and(|store| store.sessions.iter().any(|s| s.device.as_ref().is_some_and(|d| !d.is_child() && d.id == device_id)))
}

/// The Devices list order: people by name, each person's phones by
/// pairing time, and a watch right after its phone (pair.child.v1, D13).
fn order_devices(list: Vec<DeviceSessionView>) -> Vec<DeviceSessionView> {
    let (mut phones, watches): (Vec<_>, Vec<_>) = list.into_iter().partition(|d| d.parent_id.is_none());
    phones.sort_by(|a, b| a.username.cmp(&b.username).then(a.created_at.cmp(&b.created_at)));
    let mut out = Vec::with_capacity(phones.len() + watches.len());
    let mut watches: Vec<Option<DeviceSessionView>> = watches.into_iter().map(Some).collect();
    for phone in phones {
        let id = phone.id.clone();
        out.push(phone);
        for w in watches.iter_mut() {
            if w.as_ref().is_some_and(|w| w.parent_id.as_deref() == Some(id.as_str())) {
                out.extend(w.take());
            }
        }
    }
    out
}

// ─────────────────────────────────────────────────────────────────────
// pair.child.v1 (0.47.7): a watch paired through a phone
// ─────────────────────────────────────────────────────────────────────
//
// A child session is a device session for the same login, bound to a
// parent: the paired phone whose live device session made its code
// (`crate::connect_device_pairing::mint_child`). It is written as record
// version 2 ([`CHILD_RECORD_VERSION`]), ends with its parent
// ([`end_children_of_ended_parents`]), never outlives the parent's 180 days,
// reports at most Member ([`lookup_session`]), and can't be a parent.

/// Watches one phone may have (some people switch between two). Pairing one
/// more ends the phone's least recently used one (`replaced_by_newer_watch`).
pub const MAX_WATCHES_PER_PHONE: usize = 3;

/// Why a child session wasn't made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChildSessionError {
    /// The parent phone's session is gone, past its expiry, not a phone, or
    /// another login's.
    ParentEnded,
    /// The login is gone, turned off, or its epoch moved since the code was
    /// made.
    LoginChanged,
    /// `device_id` is a paired phone's own id (any login's): a watch never
    /// takes it, so a phone's keys and records stay that phone's.
    DeviceIdTaken,
    /// The session store couldn't be read or written.
    Store(String),
}

/// A new child session (shown once).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildSession {
    pub token: String,
    pub username: String,
    /// The watch's own session id (what revoke takes).
    pub session_id: String,
    /// The phone's session id.
    pub parent_id: String,
    pub expires_at: DateTime<Utc>,
    /// The parent's hard end (D7).
    pub max_expires_at: DateTime<Utc>,
}

/// Make a watch's session under the live phone session `parent_id` of
/// `username` (D5): the parent check and the insert are ONE store update. The
/// same watch install's earlier session ends (`repaired`), under this phone
/// or another of the same login; past [`MAX_WATCHES_PER_PHONE`] the phone's
/// least recently used watch ends (`replaced_by_newer_watch`). `presence`: the phone said it
/// ran the person's own check before asking for the code (a claim only,
/// D3).
pub fn create_child_session(
    username: &str,
    expected_epoch: u64,
    parent_id: &str,
    device_id: &str,
    device_name: &str,
    presence: bool,
) -> Result<ChildSession, ChildSessionError> {
    let login = login_stamp(username).filter(|l| l.epoch == expected_epoch).ok_or(ChildSessionError::LoginChanged)?;
    create_child_session_with(username, &login, parent_id, device_id, device_name, presence, None)
}

/// [`create_child_session`] keeping `attest`, how the phone said it vouched
/// for the watch (its claim, shown in the devices list).
pub(crate) fn create_child_session_with(
    username: &str,
    login: &LoginStamp,
    parent_id: &str,
    device_id: &str,
    device_name: &str,
    presence: bool,
    attest: Option<&str>,
) -> Result<ChildSession, ChildSessionError> {
    let username = normalize_username(username).map_err(|_| ChildSessionError::LoginChanged)?;
    let Some(of) = login_now(&username).filter(|l| !l.disabled && l.stamp() == *login) else {
        return Err(ChildSessionError::LoginChanged);
    };
    let token = new_token();
    let digest = token_digest(&token);
    let session_id = uuid::Uuid::new_v4().to_string();
    let now = Utc::now();
    let made = update_sessions(|store| {
        let parent = store.sessions.iter().find(|p| {
            p.session_id == parent_id
                && p.username == username
                && of.holds(p)
                && p.expires_at > now
                && p.device.as_ref().is_some_and(|d| !d.is_child())
        });
        let Some(parent) = parent else {
            return Ok(Err(ChildSessionError::ParentEnded));
        };
        if store.sessions.iter().any(|s| s.device.as_ref().is_some_and(|d| !d.is_child() && d.id == device_id)) {
            return Ok(Err(ChildSessionError::DeviceIdTaken));
        }
        let cap = device_cap(parent);
        let other_app = parent.other_app.clone();
        let mut ended = Vec::new();
        let mut i = 0;
        while i < store.sessions.len() {
            let s = &store.sessions[i];
            let replaced = s.username == username && s.device.as_ref().is_some_and(|d| d.is_child() && d.id == device_id);
            if replaced {
                ended.push(store.end_at(i, EndReason::Repaired).token_digest);
            } else {
                i += 1;
            }
        }
        loop {
            let of_phone: Vec<(usize, DateTime<Utc>, DateTime<Utc>)> = store
                .sessions
                .iter()
                .enumerate()
                .filter(|(_, s)| s.device.as_ref().is_some_and(|d| d.is_child() && d.parent.as_deref() == Some(parent_id)))
                .map(|(i, s)| (i, s.expires_at, s.created_at))
                .collect();
            if of_phone.len() < MAX_WATCHES_PER_PHONE {
                break;
            }
            // Its expiry slides with use, so the earliest is the least
            // recently used (the oldest pairing among equals).
            let Some(&(i, _, _)) = of_phone.iter().min_by_key(|(_, e, c)| (*e, *c)) else { break };
            ended.push(store.end_at(i, EndReason::ReplacedByNewerWatch).token_digest);
        }
        let expires_at = (now + Duration::days(DEVICE_SESSION_TTL_DAYS)).min(cap);
        store.sessions.push(SessionRecord {
            version: CHILD_RECORD_VERSION,
            username: username.clone(),
            token_digest: digest.clone(),
            created_at: now,
            expires_at,
            token_epoch: login.epoch,
            created_ip: None,
            user_agent: None,
            session_id: session_id.clone(),
            device: Some(DeviceBinding {
                id: device_id.to_string(),
                name: device_name.to_string(),
                paired_by: Some(format!("phone:{parent_id}")),
                paired_with_presence: presence,
                grandfathered: false,
                kind: Some(DEVICE_KIND_WATCH.to_string()),
                parent: Some(parent_id.to_string()),
                max_expires_at: Some(cap),
                attest: attest.map(str::to_string),
            }),
            other_app,
            login_id: login.login_id(),
        });
        Ok(Ok((ended, expires_at, cap)))
    })
    .map_err(ChildSessionError::Store)?;
    let (ended, expires_at, max_expires_at) = made?;
    logins_ended(&ended, (!ended.is_empty()).then(|| ended_person(&username, None)));
    Ok(ChildSession { token, username, session_id, parent_id: parent_id.to_string(), expires_at, max_expires_at })
}

/// What kind of device a presented session `token` is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionDevice {
    /// A password login's session (no device).
    Password { username: String },
    /// A paired phone: `(username, session id)`.
    Phone { username: String, session_id: String },
    /// A watch paired through a phone (pair.child.v1).
    Watch { username: String, session_id: String, parent_id: String },
}

/// The live session `token` and what device it is; `None` for anything
/// that isn't a live session. One session-store pass.
pub fn session_device(token: &str) -> Option<SessionDevice> {
    match lookup_session(token) {
        Lookup::Live(v) if !is_reserved_username(&v.username) => Some(device_of(v)),
        _ => None,
    }
}

fn device_of(v: ValidSession) -> SessionDevice {
    match v.device {
        None => SessionDevice::Password { username: v.username },
        Some(d) if d.is_child() => SessionDevice::Watch {
            username: v.username,
            session_id: v.session_id,
            parent_id: d.parent.unwrap_or_default(),
        },
        Some(_) => SessionDevice::Phone { username: v.username, session_id: v.session_id },
    }
}

/// What one pass over the session store says of a request's token: the
/// role check, the login it writes for and its credential's device all read
/// this one answer, so they never differ.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionPass {
    /// A live session: its role (a watch's at most Member) and device.
    Live { role: Role, device: SessionDevice },
    /// Not a live session: not shaped like one, the owner token, unknown,
    /// ended, or a login with a reserved name.
    NotLive,
    /// Shaped like a session token, and the session or login store couldn't
    /// be read: nothing about it is known. Counts as a watch whose login
    /// can't be told: never the person, never more than a Member.
    Unreadable,
}

impl SessionPass {
    /// The login and role of a live session.
    pub fn login(&self) -> Option<(&str, Role)> {
        match self {
            SessionPass::Live { role, device: SessionDevice::Password { username } | SessionDevice::Phone { username, .. } | SessionDevice::Watch { username, .. } } => {
                Some((username.as_str(), *role))
            }
            _ => None,
        }
    }
}

/// [`SessionPass`] for `token`: one session-store pass.
pub fn session_pass(token: &str) -> SessionPass {
    let owner = crate::hook_config::get_token();
    if !looks_like_session_token(token) || (!owner.is_empty() && bool::from(token.as_bytes().ct_eq(owner.as_bytes()))) {
        return SessionPass::NotLive;
    }
    match lookup_session(token) {
        Lookup::Live(v) if is_reserved_username(&v.username) => SessionPass::NotLive,
        Lookup::Live(v) => SessionPass::Live { role: v.role, device: device_of(v) },
        Lookup::StoreError => SessionPass::Unreadable,
        Lookup::DeviceEnded | Lookup::Unknown if store_unreadable() => SessionPass::Unreadable,
        Lookup::DeviceEnded | Lookup::Unknown => SessionPass::NotLive,
    }
}

/// The login whose watch `token` is; `None` for anything but a live watch.
pub fn watch_login(token: &str) -> Option<String> {
    match looks_like_session_token(token).then(|| session_device(token)).flatten() {
        Some(SessionDevice::Watch { username, .. }) => Some(username),
        _ => None,
    }
}

/// pair.child.v1: `token` is a live child session (a watch). Anything not
/// shaped like a session token never reaches the session store.
pub fn is_live_child_session(token: &str) -> bool {
    watch_login(token).is_some()
}

/// pair.child.v1: a child session (a watch) that ended because its parent
/// (the phone) left the store in the same update.
#[derive(Debug, Clone)]
pub(super) struct ChildEnded {
    pub(super) digest: String,
    pub(super) username: String,
    /// Removed by the cascade itself ([`end_children_of_ended_parents`]),
    /// not by the update's own change: no end site called
    /// [`logins_ended`] for it, so [`after_children_ended`] does.
    pub(super) by_cascade: bool,
}

/// After the session lock: each watch that ended with its phone gets one
/// `device-child-ended` audit row (outcome `parent_ended`), and the ones
/// the cascade removed get their own [`logins_ended`] (Sew ends their chat
/// passes, the daemon drops their held sessions).
pub(super) fn after_children_ended(children: &[ChildEnded]) {
    if children.is_empty() {
        return;
    }
    for c in children {
        crate::auth_audit::record(&crate::auth_audit::AuditEvent::new(
            "device-child-ended",
            &c.username,
            EndReason::ParentEnded.as_wire(),
            "-",
            "-",
            "api",
        ));
    }
    let cascaded: Vec<String> = children.iter().filter(|c| c.by_cascade).map(|c| c.digest.clone()).collect();
    if !cascaded.is_empty() {
        logins_ended(&cascaded, None);
    }
}

/// pair.child.v1 (D6): remove every child session whose parent session id
/// is no longer in the store, noting `parent_ended`. Returns what it
/// removed. Changes nothing (so forces no rewrite) when every child's
/// parent is there: the steady path of every request.
pub(super) fn end_children_of_ended_parents(store: &mut SessionStore) -> Vec<ChildEnded> {
    let live: std::collections::HashSet<String> = store.sessions.iter().map(|s| s.session_id.clone()).collect();
    let orphan = |s: &SessionRecord| {
        s.device.as_ref().is_some_and(|d| d.is_child() && d.parent.as_ref().is_none_or(|p| !live.contains(p)))
    };
    if !store.sessions.iter().any(orphan) {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < store.sessions.len() {
        if orphan(&store.sessions[i]) {
            let rec = store.sessions.remove(i);
            // The cascade's reason wins over none; an end site that already
            // noted one for this record (it removed it itself) isn't here.
            store.end_reasons.insert(rec.token_digest.clone(), EndReason::ParentEnded);
            out.push(ChildEnded { digest: rec.token_digest, username: rec.username, by_cascade: true });
        } else {
            i += 1;
        }
    }
    out
}

/// Every child in the store: (digest, username, parent session id).
pub(super) fn children_of(store: &SessionStore) -> Vec<(String, String, String)> {
    store
        .sessions
        .iter()
        .filter_map(|s| {
            let d = s.device.as_ref().filter(|d| d.is_child())?;
            Some((s.token_digest.clone(), s.username.clone(), d.parent.clone()?))
        })
        .collect()
}

/// The children of `before` an update removed together with their parent:
/// each is noted `parent_ended` (over the reason the update gave it). One
/// removed while its parent stays (a watch's own revoke) is left alone.
pub(super) fn note_children_ended_with_parents(store: &mut SessionStore, before: &[(String, String, String)]) -> Vec<ChildEnded> {
    if before.is_empty() {
        return Vec::new();
    }
    let digests: std::collections::HashSet<String> = store.sessions.iter().map(|s| s.token_digest.clone()).collect();
    let ids: std::collections::HashSet<String> = store.sessions.iter().map(|s| s.session_id.clone()).collect();
    let mut out = Vec::new();
    for (digest, username, parent) in before {
        if !digests.contains(digest) && !ids.contains(parent) {
            store.end_reasons.insert(digest.clone(), EndReason::ParentEnded);
            out.push(ChildEnded { digest: digest.clone(), username: username.clone(), by_cascade: false });
        }
    }
    out
}

/// pair.child.v1: the record versions this daemon reads. Version 1 is every
/// session but a child's, and never carries a child's fields; version 2
/// ([`CHILD_RECORD_VERSION`]) is only a watch with a parent. Anything else
/// fails closed (dropped on load).
pub(super) fn record_shape_ok(r: &SessionRecord) -> bool {
    let child_fields = r
        .device
        .as_ref()
        .is_some_and(|d| d.kind.is_some() || d.parent.is_some() || d.max_expires_at.is_some() || d.attest.is_some());
    match r.version {
        SESSION_RECORD_VERSION => !child_fields,
        CHILD_RECORD_VERSION => r.device.as_ref().is_some_and(DeviceBinding::is_child),
        _ => false,
    }
}
