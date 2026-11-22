//! The status line (§5.1), one line at the very bottom, under the input
//! box: the state first (`Working <elapsed>`, `Idle`, `Waiting on you` in
//! yellow, `Stopped` or `Error` in red, `Raw CLI`), then provider · model,
//! tokens this turn, and the queue only when non-empty (`1 queued` or
//! `1 steering`), with `^O raw CLI` pinned to the right. When narrow it
//! drops tokens, then the model, then the provider; the state and the key
//! hint always stay.

use std::time::Duration;

use ratatui::text::{Line, Span};

use super::blocks::{dim, red, yellow};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Starting,
    Idle,
    Working(Duration),
    WaitingOnYou,
    Stopped,
    Error,
    Raw,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    pub provider: String,
    pub model: Option<String>,
    pub tokens: Option<u64>,
    pub queued: usize,
    pub steering: usize,
    /// A short note shown for a moment in place of provider, model and
    /// tokens ("^D doesn't close the agent"); never in scrollback.
    pub flash: Option<String>,
}

/// The key hint, always shown.
pub const HINT: &str = "^O raw CLI";

fn state_span(s: &State) -> Span<'static> {
    match s {
        State::Starting => Span::raw("Starting"),
        State::Idle => Span::raw("Idle"),
        State::Working(d) => {
            let secs = d.as_secs();
            Span::raw(format!("Working {}:{:02}", secs / 60, secs % 60))
        }
        State::WaitingOnYou => Span::styled("Waiting on you", yellow()),
        State::Stopped => Span::styled("Stopped", red()),
        State::Error => Span::styled("Error", red()),
        State::Raw => Span::raw("Raw CLI"),
    }
}

pub fn tokens_label(n: u64) -> String {
    if n >= 1000 {
        format!("{:.1}k tokens", n as f64 / 1000.0)
    } else {
        format!("{n} tokens")
    }
}

/// The line for `width` columns.
pub fn line(state: &State, s: &Status, width: usize) -> Line<'static> {
    let head = state_span(state);
    if let Some(f) = &s.flash {
        let middle = format!(" · {f}");
        let pad = width.saturating_sub(head.width() + Span::raw(middle.as_str()).width() + HINT.len()).max(2);
        return Line::from(vec![
            head,
            Span::styled(middle, yellow()),
            Span::raw(" ".repeat(pad)),
            Span::styled(HINT, dim()),
        ]);
    }
    let queue = if s.steering > 0 {
        Some(format!("{} steering", s.steering))
    } else if s.queued > 0 {
        Some(format!("{} queued", s.queued))
    } else {
        None
    };
    // In dropping order: tokens, model, provider. The queue stays.
    let mut provider = (!s.provider.is_empty()).then(|| s.provider.clone());
    let mut model = s.model.clone();
    let mut tokens = s.tokens.map(tokens_label);
    loop {
        let parts: Vec<&String> = [provider.as_ref(), model.as_ref(), tokens.as_ref(), queue.as_ref()].into_iter().flatten().collect();
        let mut middle = String::new();
        for p in &parts {
            middle.push_str(" · ");
            middle.push_str(p);
        }
        let used = head.width() + Span::raw(middle.as_str()).width() + 2 + HINT.len();
        if used <= width || (tokens.is_none() && model.is_none() && provider.is_none()) {
            let pad = width.saturating_sub(head.width() + Span::raw(middle.as_str()).width() + HINT.len()).max(2);
            return Line::from(vec![
                head,
                Span::raw(middle),
                Span::raw(" ".repeat(pad)),
                Span::styled(HINT, dim()),
            ]);
        }
        if tokens.take().is_some() {
            continue;
        }
        if model.take().is_some() {
            continue;
        }
        provider = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(l: &Line<'_>) -> String {
        l.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    fn full() -> Status {
        Status { provider: "Codex".into(), model: Some("gpt-5.x".into()), tokens: Some(12_400), queued: 1, steering: 0, flash: None }
    }

    #[test]
    fn the_order_is_state_provider_model_tokens_queue_then_the_hint() {
        let l = plain(&line(&State::Working(Duration::from_secs(42)), &full(), 80));
        assert!(l.starts_with("Working 0:42 · Codex · gpt-5.x · 12.4k tokens · 1 queued"), "{l}");
        assert!(l.trim_end().ends_with(HINT));
        assert_eq!(Span::raw(l.as_str()).width(), 80);
    }

    #[test]
    fn narrowing_drops_tokens_then_model_then_provider() {
        let s = full();
        let at = |w| plain(&line(&State::Idle, &s, w));
        assert!(at(60).contains("12.4k"));
        let w1 = at(48);
        assert!(!w1.contains("tokens") && w1.contains("gpt-5.x"), "{w1}");
        let w2 = at(38);
        assert!(!w2.contains("gpt") && w2.contains("Codex"), "{w2}");
        let w3 = at(26);
        assert!(!w3.contains("Codex") && w3.starts_with("Idle") && w3.contains("1 queued") && w3.ends_with(HINT), "{w3}");
        let tiny = at(5);
        assert!(tiny.starts_with("Idle") && tiny.ends_with(HINT), "the state and the hint always stay");
    }

    #[test]
    fn waiting_is_yellow_and_stopped_red() {
        use ratatui::style::Color;
        assert_eq!(line(&State::WaitingOnYou, &full(), 80).spans[0].style.fg, Some(Color::Yellow));
        assert_eq!(line(&State::Stopped, &full(), 80).spans[0].style.fg, Some(Color::Red));
        assert!(plain(&line(&State::Idle, &Status { steering: 1, ..full() }, 80)).contains("1 steering"));
        let f = plain(&line(&State::Idle, &Status { flash: Some("^D doesn't close the agent".into()), ..full() }, 80));
        assert!(f.starts_with("Idle · ^D doesn't close the agent") && f.ends_with(HINT), "{f}");
    }
}
