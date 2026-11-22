//! The "Waiting on you" band (§5.1): in the live region between the
//! stream and the input box, a yellow bar in the gutter, "Waiting on you",
//! the question in plain words, the options, and in dim "Answer on the card
//! in the Thread." Once answered, one line goes into scrollback
//! ([`answered_line`]).
//!
//! **Display only**: the pane does not answer the band itself, by number
//! keys or otherwise, and sends no `approval_closed` of its own; the answer
//! comes from the Thread as an `answer` command. Answering in the pane is a
//! small addition if the owner keeps it.

use k5_agent_proto::ApprovalAsked;
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::ansi::clean;
use super::blocks::{dim, yellow};

const BAR: &str = "▌ ";

/// The band's lines for one open request.
pub fn lines(ask: &ApprovalAsked) -> Vec<Line<'static>> {
    let bar = || Span::styled(BAR, yellow());
    let mut out = vec![Line::from(vec![bar(), Span::styled("Waiting on you", yellow())])];
    out.push(Line::from(vec![bar(), Span::raw(clean(&ask.title).replace('\n', " "))]));
    if let Some(d) = ask.detail.as_deref().map(clean).filter(|d| !d.trim().is_empty()) {
        let first = d.lines().next().unwrap_or("").to_owned();
        out.push(Line::from(vec![bar(), Span::styled(first, dim())]));
    }
    if !ask.options.is_empty() {
        let mut spans = vec![bar()];
        for (i, o) in ask.options.iter().enumerate() {
            if i > 0 {
                spans.push(Span::styled(" · ", dim()));
            }
            spans.push(Span::raw(clean(&o.label)));
        }
        out.push(Line::from(spans));
    }
    out.push(Line::from(vec![bar(), Span::styled("Answer on the card in the Thread.", dim())]));
    out
}

/// The band while the link to the daemon is lost (the pane is detached):
/// the agent keeps running here, and messages from the product can't reach
/// it until the link is back.
pub fn detached_lines() -> Vec<Line<'static>> {
    let bar = || Span::styled(BAR, yellow());
    let name = k2_client::brand::PRODUCT_NAME;
    vec![
        Line::from(vec![bar(), Span::styled(format!("Lost the link to {name}."), yellow())]),
        Line::from(vec![
            bar(),
            Span::styled(format!("The agent keeps running here; messages from {name} can't reach it until the link is back."), dim()),
        ]),
    ]
}

/// The one scrollback line after an answer: "Answered: Allow once (in the
/// Thread)".
pub fn answered_line(answer: &str) -> Line<'static> {
    Line::from(vec![
        Span::styled(BAR, yellow()),
        Span::styled(format!("Answered: {} (in the Thread)", clean(answer)), Style::default()),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use k5_agent_proto::{ApprovalOption, ApprovalOptionKind};

    fn plain(l: &Line<'_>) -> String {
        l.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn the_band_says_waiting_the_question_the_options_and_where_to_answer() {
        let ask = ApprovalAsked {
            request_id: "r1".into(),
            turn_id: None,
            item_id: None,
            title: "Run rm -rf build?".into(),
            detail: None,
            detail_cut: false,
            options: vec![
                ApprovalOption { id: "a".into(), label: "Allow once".into(), kind: ApprovalOptionKind::AllowOnce },
                ApprovalOption { id: "b".into(), label: "Always allow".into(), kind: ApprovalOptionKind::AllowAlways },
                ApprovalOption { id: "c".into(), label: "Deny".into(), kind: ApprovalOptionKind::RejectOnce },
            ],
            true_stop: false,
        };
        let l: Vec<String> = lines(&ask).iter().map(plain).collect();
        assert_eq!(
            l,
            vec![
                "▌ Waiting on you",
                "▌ Run rm -rf build?",
                "▌ Allow once · Always allow · Deny",
                "▌ Answer on the card in the Thread.",
            ]
        );
        assert_eq!(plain(&answered_line("Allow once")), "▌ Answered: Allow once (in the Thread)");
    }
}
