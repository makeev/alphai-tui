//! One-line prompts for tickers, holdings, price alerts and AlphAI setup.
//!
//! Deliberately not a form. The watchlist used to be reachable only
//! through CLI arguments or by hand-editing the config, which meant
//! quitting the app to follow a name someone just mentioned. One line and
//! two keys is the whole interaction, and a position is two numbers, so
//! it fits the same line rather than earning a screen.

use ratatui::Frame;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

use crate::app::{App, PromptKind};
use crate::ui::hits::{Modal, Press};
use crate::ui::marked::{Marked, hint_line, record_lines};
use crate::ui::{centered, keycap};

/// Wide enough for the hint line, which is the longest thing in the box.
const WIDTH: u16 = 56;

pub fn render(f: &mut Frame, app: &mut App) {
    let theme = &app.theme;
    let prompt = &app.prompt;
    let enter = |word| ("enter", word, Some(Press::ENTER));
    let esc = ("esc", "cancel", Some(Press::ESC));
    let (title, hints) = match prompt.kind {
        PromptKind::Alert => {
            super::alerts::render_prompt(f, app);
            return;
        }
        PromptKind::Ticker => (
            " Add ticker ".to_string(),
            vec![enter("add"), esc, ("", "Save in settings keeps it", None)],
        ),
        PromptKind::AlphaiKey => (" Connect AlphAI ".to_string(), vec![enter("save key"), esc]),
        // The position line is saved to the config the moment it is
        // entered, so the hint says so rather than pointing at Save.
        PromptKind::Position => (
            format!(" Position · {} ", prompt.target),
            vec![
                ("", "qty avg", None),
                enter("save"),
                ("", "empty clears", None),
                esc,
            ],
        ),
    };
    // Three lines of content plus the frame: input, message, hint.
    let area = centered(f.area(), WIDTH, 5);
    f.render_widget(Clear, area);

    // A block cursor rather than a real one: the terminal's cursor is left
    // hidden for the whole app, and one more glyph is cheaper than turning
    // it on and placing it for a single overlay.
    let (label, input) = if prompt.kind == PromptKind::AlphaiKey {
        (" API key  ", super::settings::masked_input(&prompt.input))
    } else {
        (" ", prompt.input.clone())
    };
    let typed = Line::from(vec![
        Span::raw(label),
        Span::styled(input, Style::new().bold()),
        Span::styled("▏", Style::new().fg(theme.accent)),
    ]);
    let message = match &prompt.error {
        Some(err) => Line::styled(format!(" {err}"), Style::new().fg(theme.error)).into(),
        None if prompt.kind == PromptKind::AlphaiKey => Marked::copy(
            " Paste your key from alphai.io → Account → API keys",
            theme.subtle(),
            theme,
        ),
        None => Marked::default(),
    };
    let lines = [
        Marked::from(typed),
        message,
        hint_line(&hints, keycap::key_style(theme), theme),
    ];
    let block = theme.modal().title(theme.heading(title));
    let inner = block.inner(area);
    let text: Vec<Line> = lines.iter().map(|l| l.line.clone()).collect();
    f.render_widget(Paragraph::new(text).block(block), area);
    app.hits.overlay(area, Modal::Prompt);
    record_lines(&mut app.hits, &lines, inner, 0);
}
