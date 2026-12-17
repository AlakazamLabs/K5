//! The message text helpers, out of workspace_msg.rs (its line limit): the
//! `[from <name>]` stamp and its quoting, the sanitizers for typed text,
//! and the owner's `from`. Code moves only; the parent re-exports every
//! item, so callers are unchanged.

use super::*;

// ─────────────────────────────────────────────────────────────────────
// Bytes formatter — `[from <name>] <text>` prefix
// ─────────────────────────────────────────────────────────────────────

/// Format the wire bytes that go into the recipient's PTY. Compact
/// prefix on the first line; multi-line text keeps the prefix on
/// line 1 only, subsequent lines flow unprefixed.
///
/// Examples:
/// - `format_message("scout_v3", "hello", "")` → `"[from scout_v3] hello"`
/// - `format_message("scout_v3", "line1\nline2", "")` →
///   `"[from scout_v3] line1\nline2"`
/// - `format_message("scout_v3", "hi", "/loop")` →
///   `"/loop [from scout_v3] hi"` — `command` (trimmed) is prepended at
///   the VERY FRONT, before the `[from <name>]` prefix. Used to deliver
///   slash-commands (e.g. `/loop`, `/goal`) to the recipient's TUI.
/// - Empty `command` (the default) leaves the message unchanged.
/// - Empty `from` defaults to `external` (defense in depth; CLI should
///   already do this auto-derive, but we never let an empty prefix
///   reach the recipient).
/// - UUID-shaped `from` (passport / `projects.id`) is rewritten to the
///   agent display name before framing — last-mile guard so `k2 msg` /
///   `k2 talk` never inject `[from <uuid>]` into a chat.
pub fn format_message(from: &str, text: &str, command: &str) -> String {
    let sender = stamp_name(from, "external");
    let text = &quote_stamp_lines(&clean_person_text(text));
    // thread-context-v1: K2's own line rides on its own line BEFORE the
    // stamp, never inside it (see [`command_with_lead_line`]).
    if let Some((cmd, lead)) = command.split_once(LEAD_LINE_SEP) {
        let (cmd, lead) = (cmd.trim(), lead.trim());
        let head = if cmd.is_empty() { lead.to_string() } else { format!("{cmd} {lead}") };
        return format!("{head}\n[from {sender}] {text}");
    }
    let command = command.trim();
    if command.is_empty() {
        format!("[from {sender}] {text}")
    } else {
        format!("{command} [from {sender}] {text}")
    }
}

/// Separates a composer slash-command from K2's own lead line inside the
/// `command` a delivery carries (thread-context-v1, the Board context
/// line). A control character: no composer command and no checked context
/// line can hold one, so only [`command_with_lead_line`] makes it.
pub const LEAD_LINE_SEP: char = '\u{1e}';

/// The `command` for a delivery whose PTY line starts with K2's own `lead`
/// line (thread-context-v1): [`format_message`] writes `<command> <lead>`
/// (the slash-command stays at the very front) and the `[from <name>]`
/// stamp line under it, so the lead is never inside the person's stamp.
pub fn command_with_lead_line(command: &str, lead: &str) -> String {
    format!("{}{LEAD_LINE_SEP}{}", command.trim(), lead.trim())
}

/// Composer slash-commands the GUI picker may send. `k2 msg --command`
/// still accepts arbitrary strings; this allowlist is composer-only.
pub const COMPOSER_SLASH_COMMANDS: &[&str] = &["/compact", "/goal"];

/// Normalize a composer `command` field.
///
/// - Empty / whitespace → `Ok(None)` (no slash prefix).
/// - Optional missing slash, case-insensitive exact match against
///   [`COMPOSER_SLASH_COMMANDS`] → `Ok(Some("/compact"))` or `"/goal"`.
/// - Anything else (`/exit`, `/loop`, `/compact now`, garbage) → `Err`.
///   Callers must NOT inject on `Err`.
pub fn normalize_composer_slash_command(raw: &str) -> Result<Option<&'static str>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let with_slash = if trimmed.starts_with('/') {
        trimmed.to_ascii_lowercase()
    } else {
        format!("/{}", trimmed.to_ascii_lowercase())
    };
    for &canonical in COMPOSER_SLASH_COMMANDS {
        if with_slash == canonical {
            return Ok(Some(canonical));
        }
    }
    Err(format!("unknown composer command: {trimmed}"))
}

/// Composer 1a (D3) — attributed bytes formatter for the session-scoped
/// `send-message` route. ALWAYS produces a non-empty `[from <name>]`
/// prefix. The sender is resolved server-side from the auth token by the
/// caller (NEVER from the request body); this helper just frames it.
///
/// Deliberately distinct from [`format_message`]:
/// - It does NOT fall back to `external` (that is `k2 msg`'s defense-in-
///   depth fallback and must stay there) — an empty `from` here falls
///   back to `owner` (1a is owner-token-only), so an injection is never
///   unattributed (red-team C3).
/// - Slash-commands use [`format_message_user_with_command`] so `/compact`
///   lands at the VERY FRONT (`/compact [from owner] hi`). Stuffing the
///   slash into `text` would yield `[from owner] /compact …` and the TUI
///   would not treat it as a command. Empty command is identical to this
///   helper's historical output.
pub fn format_message_user(from: &str, text: &str) -> String {
    format_message_user_with_command(from, text, "")
        .expect("empty composer slash command is always allowed")
}

/// Like [`format_message_user`], with an optional composer slash-command
/// prepended at the VERY FRONT (same shape as [`format_message`], owner
/// fallback). Unknown commands return `Err` and must not be injected.
pub fn format_message_user_with_command(
    from: &str,
    text: &str,
    command: &str,
) -> Result<String, String> {
    let sender = stamp_name(from, "owner");
    let text = &quote_stamp_lines(&clean_person_text(text));
    match normalize_composer_slash_command(command)? {
        None => Ok(format!("[from {sender}] {text}")),
        Some(cmd) => Ok(format!("{cmd} [from {sender}] {text}")),
    }
}

/// The words K2's own stamps start with (prd-postal-in-k2-v1 §5.4,
/// 11-08 answer 7). A line of a message's body that starts like one could
/// pass for K2's label or another sender's.
pub const STAMP_STARTS: [&str; 6] = ["[from ", "[postal ", "[guest ", "[thread:", "[project:", "[inbox:"];

/// Does `line` start like one of K2's stamps? Leading whitespace and the
/// invisible and bidi characters a terminal doesn't show are skipped first,
/// and case is ignored.
pub fn looks_like_stamp(line: &str) -> bool {
    let seen = crate::overlay_routes::strip_untrusted_controls(line);
    let head: String = seen.trim_start().chars().take(10).collect::<String>().to_ascii_lowercase();
    STAMP_STARTS.iter().any(|s| head.starts_with(s))
}

/// A message body with every line after the first that starts like a stamp
/// ([`looks_like_stamp`]) quoted (`> `), on every delivery path (S2): no
/// body can start a line that reads as K2's label or another sender's. A
/// line starts after `\n`, `\r`, or a vertical tab, form feed, NEL, line or
/// paragraph separator; the breaks themselves are kept as sent.
pub fn quote_stamp_lines(text: &str) -> String {
    let is_break = |c: char| matches!(c, '\n' | '\r' | '\u{0b}' | '\u{0c}' | '\u{85}' | '\u{2028}' | '\u{2029}');
    if !text.contains(is_break) {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len() + 8);
    let mut rest = text;
    let mut first = true;
    loop {
        let end = rest.find(is_break).unwrap_or(rest.len());
        let line = &rest[..end];
        if !first && looks_like_stamp(line) {
            out.push_str("> ");
        }
        out.push_str(line);
        first = false;
        if end == rest.len() {
            break;
        }
        let brk = rest[end..].chars().next().unwrap_or('\n');
        out.push(brk);
        rest = &rest[end + brk.len_utf8()..];
    }
    out
}

/// The name in `[from <name>]`: no line break or control character, so a
/// free-form `from` (`/v1`'s) can't start a line of its own.
fn stamp_name(from: &str, empty_fallback: &str) -> String {
    humanize_chat_from(from, empty_fallback).chars().filter(|c| !c.is_control()).collect()
}

/// Who a delivered line says it is from. A guest is its own kind of sender, not
/// a name: nothing in a `from` string (`/v1`'s is free-form) can make a
/// `[guest …]` stamp, and a guest's line never has the `[from X]` shape of a
/// person on this box (security review 2026-11-02).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sender<'a> {
    Named(&'a str),
    /// [`guest_label`]'s words.
    Guest(&'a str),
    /// A Postal message from outside this server (prd-postal-in-k2-v1 S0,
    /// P17): the inside of K2's own label, `postal <address> · <badge>`
    /// ([`postal_label`]). Untrusted text: the label stands on its own line,
    /// every line of the body is quoted (the first too), the body loses
    /// every control, bidi and invisible character, and the inject
    /// chokepoint holds it when the terminal has bracketed paste off.
    Postal(&'a str),
    /// A message held since before ([`crate::held_messages`]): its payload,
    /// stamped and cleaned when it was sent, typed in as it is.
    Held { payload: &'a str, untrusted: bool },
}

impl<'a> Sender<'a> {
    pub(super) fn name(self) -> &'a str {
        match self {
            Sender::Named(n) | Sender::Guest(n) | Sender::Postal(n) => n,
            Sender::Held { .. } => "held",
        }
    }

    /// Text from outside this server's people and agents, which the inject
    /// chokepoint treats as untrusted by type (never by sniffing the line).
    pub fn is_untrusted(self) -> bool {
        matches!(self, Sender::Postal(_) | Sender::Held { untrusted: true, .. })
    }
}

/// The inside of a Postal message's label: `postal <address> · <badge>`.
/// `address` is a parsed Postal address (`k2_core::postal::parse_address`)
/// and `badge` K2's own delivery id; neither can leave the brackets.
pub fn postal_label(address: &str, badge: &str) -> String {
    let clean = |s: &str| -> String { s.chars().filter(|c| !c.is_control() && !matches!(c, '[' | ']')).collect() };
    format!("postal {} · {}", clean(address).trim(), clean(badge).trim())
}

/// Every line of `text` quoted (`> `), the first included; an empty line is
/// a bare `>`. Every kind of line break counts as one (the Voice & Chat only
/// shape, security review M4), so no text can start a line of its own.
pub fn quote_every_line(text: &str) -> String {
    let unified = text.replace("\r\n", "\n").replace(['\r', '\u{0b}', '\u{0c}', '\u{85}', '\u{2028}', '\u{2029}'], "\n");
    unified
        .split('\n')
        .map(|l| if l.is_empty() { ">".to_string() } else { format!("> {l}") })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The inside of a guest's stamp: `guest <who>`, with no way out of the brackets.
pub fn guest_label(who: &str) -> String {
    let clean: String = sanitize_inject_text(who).chars().filter(|c| !c.is_control() && !matches!(c, '[' | ']')).collect();
    format!("guest {}", clean.trim())
}

/// A guest's words with every line after the first quoted (`> `), so nothing
/// they type can start a line that reads as a person's or as K2's own. Every
/// kind of line break counts as one.
pub fn quote_guest_lines(text: &str) -> String {
    let unified = text.replace("\r\n", "\n").replace(['\r', '\u{0b}', '\u{0c}', '\u{85}', '\u{2028}', '\u{2029}'], "\n");
    let mut lines = unified.split('\n');
    let mut out = lines.next().unwrap_or("").to_string();
    for line in lines {
        out.push_str(if line.is_empty() { "\n>" } else { "\n> " });
        out.push_str(line);
    }
    out
}

/// [`format_message`] for any [`Sender`]. A guest has no composer command.
pub fn format_sender(sender: Sender<'_>, text: &str, command: &str) -> String {
    match sender {
        Sender::Named(from) => format_message(from, text, command),
        Sender::Guest(label) => format!("[{label}] {}", clean_person_text(text)),
        Sender::Held { payload, .. } => payload.to_string(),
        Sender::Postal(label) => {
            format!("[{label}]\n{}", quote_every_line(&crate::overlay_routes::strip_untrusted_controls(&sanitize_inject_text(text))))
        }
    }
}

/// The `[from …]` label a sender string renders as (handle for a UUID).
pub fn humanize_from(from: &str) -> String {
    humanize_chat_from(from, "external")
}

/// Last-mile chat attribution: stamp the **handle** (D18), never a
/// display name or a bare project/passport UUID.
fn humanize_chat_from(from: &str, empty_fallback: &str) -> String {
    let trimmed = from.trim();
    if trimmed.is_empty() {
        return empty_fallback.to_string();
    }
    if !is_uuid_shape(trimmed) {
        return trimmed.to_string();
    }
    // Passport / projects.id → handle.
    if let Some(path) = resolve_workspace(trimmed) {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if let Some(id) = resolve_project_id(&conn, &path) {
            if let Ok(handle) =
                k2_core::workspace_session_handles::workspace_address_name(&conn, &id)
            {
                if !handle.trim().is_empty() && !is_uuid_shape(handle.trim()) {
                    return handle;
                }
            }
        }
        if let Some(base) = Path::new(&path)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .filter(|s| !s.trim().is_empty() && !is_uuid_shape(s.trim()))
        {
            return base;
        }
    }
    // Unresolvable passport — still never emit the raw UUID into chat.
    empty_fallback.to_string()
}

fn is_uuid_shape(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b[8] == b'-'
        && b[13] == b'-'
        && b[18] == b'-'
        && b[23] == b'-'
        && s.bytes()
            .enumerate()
            .all(|(i, c)| matches!(i, 8 | 13 | 18 | 23) || c.is_ascii_hexdigit())
}

// ─────────────────────────────────────────────────────────────────────
// Composer 1a — per-session injection lock + payload sanitization
// ─────────────────────────────────────────────────────────────────────

/// Composer 1a (D5 / red-team H2) — neutralize bracketed-paste
/// close-marker breakout. A payload containing a raw `ESC` (`0x1b`) —
/// most dangerously `ESC[201~` — would end paste mode early, so the
/// remainder of the "message" is interpreted as live keystrokes: exactly
/// the splice this feature exists to prevent. We strip EVERY raw `ESC`
/// byte BEFORE the bracketed-paste frame is added, so `[201~` (and any
/// other escape sequence) is left as inert literal text inside the
/// frame. Applied at the shared injection chokepoint so `k2 msg` payloads
/// get the same protection.
pub fn sanitize_inject_text(text: &str) -> String {
    text.chars().filter(|&c| c != '\u{1b}').collect()
}

/// A person's, guest's or agent's words as they are typed into a session
/// (0.46.20): no escape or other control character but line breaks and
/// tabs (`\r\n` and a lone `\r` become `\n`), and no direction-override
/// or invisible character.
pub fn clean_person_text(text: &str) -> String {
    let unified = text.replace("\r\n", "\n").replace('\r', "\n");
    let no_esc = sanitize_inject_text(&unified);
    no_esc.split('\t').map(crate::overlay_routes::strip_untrusted_controls).collect::<Vec<_>>().join("\t")
}

/// [`clean_person_text`] on one line: text K2 puts inside a line of its own
/// (a notice) gets no line break of its own either.
pub fn clean_inline(text: &str) -> String {
    let one_line: String = text.chars().map(|c| if matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}') { ' ' } else { c }).collect();
    clean_person_text(&one_line).replace('\t', " ")
}

/// A line a Voice & Chat only login sent (security review M4): its stamp
/// is `[guest <login> (Voice & Chat only)]` (`overlay_routes::post_voice_chat`).
pub fn is_voice_chat_line(payload: &str) -> bool {
    let first = payload.lines().next().unwrap_or("");
    first.starts_with("[guest ") && first.contains(&format!("{}]", crate::overlay_routes::VC_LABEL_SUFFIX))
}

/// Hold a Voice & Chat only line when the terminal doesn't have bracketed
/// paste on (M4): typed raw, each of its lines would submit by itself.
pub fn voice_chat_paste_hold(payload: &str, bracketed_paste: bool) -> bool {
    is_voice_chat_line(payload) && !bracketed_paste
}

// ─────────────────────────────────────────────────────────────────────
// "Your display name" — owner `from` resolution (D3)
// ─────────────────────────────────────────────────────────────────────

/// Max length of a resolved owner display name. Mirrors
/// [`k2_core::workspace::display::validate_display_name`]'s 64-char
/// ceiling so the attributed `[from <name>]` prefix can never balloon.
pub(super) const OWNER_DISPLAY_NAME_MAX: usize = 64;

/// Sanitize a user-configured owner display name before it is embedded
/// into [`format_message_user`]'s `[from <name>]` prefix and injected
/// into a PTY.
///
/// The name flows into the SAME PTY-injection chokepoint as the
/// composer's text payload, so it gets the same anti-splice treatment
/// and then some: it must additionally stay on ONE line (a raw newline
/// would break the single-line prefix). Steps:
///   1. Strip raw `ESC` (`0x1b`) via the shared [`sanitize_inject_text`]
///      chokepoint (red-team H2 / D5 — no bracketed-paste breakout).
///   2. Drop every remaining ASCII/Unicode control char (newlines, CR,
///      tab, other C0/C1) — these would corrupt the one-line prefix.
///   3. Trim surrounding whitespace.
///   4. Cap to [`OWNER_DISPLAY_NAME_MAX`] chars.
///
/// Returns `None` when nothing usable survives, so the caller falls back
/// to the literal `"owner"`.
pub fn sanitize_owner_display_name(name: &str) -> Option<String> {
    // Step 1 — shared ESC-stripping chokepoint (anti-splice).
    let no_esc = sanitize_inject_text(name);
    // Step 2 — drop any remaining control chars (newlines/CR/tab/etc.).
    let cleaned: String = no_esc.chars().filter(|c| !c.is_control()).collect();
    // Step 3 — trim.
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Step 4 — cap length (char-wise, never splitting a multi-byte char).
    Some(trimmed.chars().take(OWNER_DISPLAY_NAME_MAX).collect())
}

/// Pure resolver (D3): given the configured `owner_display_name` exactly
/// as stored in app_settings, produce the attributed `from`. Sanitizes
/// for safe PTY injection; falls back to `"owner"` when unset / blank /
/// all-control. Kept separate from [`resolve_owner_from`] so it is unit-
/// testable without touching `~/.k2/settings.json`.
pub fn owner_from_or_default(configured: Option<&str>) -> String {
    configured
        .and_then(sanitize_owner_display_name)
        .unwrap_or_else(|| "owner".to_string())
}

/// D3 entrypoint for the `send-message` route: resolve the OWNER's
/// attributed `from`. 0.46.0 (identity = username
/// everywhere it matters): the shared stamp rule
/// `k2_core::person_name::sender_identity(Sender::OwnerToken)` — the
/// owner's linked account's USERNAME (the primary of `ownerAccounts`),
/// falling back to `"owner"` when nothing is linked. The old
/// `ownerDisplayName` setting is no longer read here; real names are
/// display only (`/cli/people/name`).
///
/// **D3 holds:** the name is read ONLY from server-side state — NEVER
/// from the request body — so a client cannot spoof the attribution.
pub fn resolve_owner_from() -> String {
    owner_from_or_default(Some(&k2_core::person_name::sender_identity_now(k2_core::person_name::Sender::OwnerToken)))
}
