//! Help overlay (? anywhere): every action with the keys it is actually
//! bound to right now and its snake_case name for `[keybindings]`. Pure
//! render over the live `Keymap`, so a remap shows up here too.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use unicode_width::UnicodeWidthStr;

use crate::app::App;
use crate::keymap::{ACTIONS, Action, action_name};
use crate::ui::hits::{Modal, Press};
use crate::ui::marked::hint_line;
use crate::ui::{centered, keycap, pad_right, wrap_text};

/// One line of the table. The coverage test walks `ACTIONS` against this
/// table, so a new action cannot ship without a help row.
enum Row {
    Group(&'static str),
    Act(Action, &'static str),
    Fixed(&'static str, &'static str),
}

static GENERAL: &[Row] = &[
    Row::Group("Global"),
    Row::Act(Action::Help, "show or hide help"),
    Row::Act(Action::Settings, "open settings"),
    Row::Act(Action::Refresh, "refresh prices and data"),
    Row::Act(Action::ToggleBare, "toggle header/footer"),
    Row::Act(Action::ToggleMouse, "toggle mouse capture"),
    Row::Act(Action::NextTheme, "next color preset"),
    Row::Act(Action::PrevTheme, "previous color preset"),
    Row::Act(Action::Quit, "quit"),
    Row::Fixed("esc", "close, step back or quit"),
    Row::Fixed("ctrl-c", "force quit"),
    Row::Group("Navigate"),
    Row::Act(Action::NextView, "next view"),
    Row::Act(Action::PrevView, "previous view"),
    Row::Fixed("1-9, 0", "jump to a view"),
    Row::Act(Action::Up, "previous ticker or row"),
    Row::Act(Action::Down, "down, page at feed end"),
    Row::Act(Action::Left, "previous ticker, news in Split"),
    Row::Act(Action::Right, "next ticker, back in Split"),
    Row::Act(Action::PageUp, "scroll up one page"),
    Row::Act(Action::PageDown, "scroll down one page"),
    Row::Act(Action::Open, "open link or connect AlphAI"),
    Row::Act(Action::Card, "read the selected item"),
];

static BY_VIEW: &[Row] = &[
    Row::Group("Watchlist & portfolio"),
    Row::Act(Action::AddTicker, "add a ticker"),
    Row::Act(Action::FindTicker, "find a watchlist ticker"),
    Row::Act(Action::RemoveTicker, "remove the selected ticker"),
    Row::Act(Action::Position, "edit the selected holding"),
    Row::Act(Action::PriceAlert, "set, rearm or clear an alert"),
    Row::Group("Feeds & layouts"),
    Row::Act(Action::CycleScope, "cycle scope, filter or order"),
    Row::Act(Action::CycleLayout, "Split/News/Insider/Summary layout"),
    Row::Act(Action::Brief, "Morning Brief in Summary"),
    Row::Act(Action::ScoreUp, "raise the minimum feed score"),
    Row::Act(Action::ScoreDown, "lower the minimum feed score"),
    Row::Act(Action::Categories, "choose news categories"),
    Row::Act(Action::InsiderChart, "Form 4 window (3m, 12m, off)"),
    Row::Group("Chart"),
    Row::Act(Action::ChartStyle, "candles or line chart"),
    Row::Act(Action::ToggleSma, "toggle moving averages"),
    Row::Act(Action::ToggleRsi, "toggle the RSI panel"),
    Row::Act(Action::ToggleVolume, "toggle the volume panel"),
    Row::Act(Action::NewsMarkers, "mark news on the candles"),
    Row::Act(Action::ToggleExtended, "pre/post-market candles"),
    Row::Act(Action::MaType, "simple or exponential MA"),
    Row::Act(Action::NextPreset, "next range and interval"),
    Row::Act(Action::PrevPreset, "previous range and interval"),
];

pub fn render(f: &mut Frame, app: &mut App) {
    const GAP: u16 = 2;
    const MIN_COLUMN: u16 = 51;
    // Two cells outside each side of the modal and one for each border.
    let available = f.area().width.saturating_sub(6);
    let wide = available >= 2 * MIN_COLUMN + GAP;
    let (width, columns) = if wide {
        let w = ((available - GAP) / 2).min(65);
        (
            w,
            vec![
                column(GENERAL.iter(), app, w, 9),
                column(BY_VIEW.iter(), app, w, 3),
            ],
        )
    } else {
        let w = available.min(70);
        (w, vec![column(GENERAL.iter().chain(BY_VIEW), app, w, 9)])
    };
    let rows = columns.iter().map(Vec::len).max().unwrap_or_default();
    let height = u16::try_from(rows).unwrap_or(u16::MAX);
    let box_width = if wide { width * 2 + GAP } else { width };
    let area = centered(f.area(), box_width + 2, height.saturating_add(2));
    let max_scroll = height.saturating_sub(area.height.saturating_sub(2));
    app.help.scroll = app.help.scroll.min(max_scroll);
    let plate = keycap::key_style(&app.theme);
    let mut footer = hint_line(&[("esc", "close", Some(Press::ESC))], plate, &app.theme);
    footer.push(" ", app.theme.subtle());
    if max_scroll > 0 {
        for (actions, label) in [
            ([Action::Up, Action::Down], "scroll"),
            ([Action::PageUp, Action::PageDown], "page"),
        ] {
            let keys = app.keymap.labels(&actions);
            let hint = format!("· {keys} {label} ");
            if !keys.is_empty() && footer.line.width() + hint.width() <= usize::from(box_width) {
                footer.push(hint, app.theme.subtle());
            }
        }
    }
    f.render_widget(Clear, area);
    let config_hint = if box_width >= 42 {
        " [keybindings] in config.toml "
    } else if box_width >= 22 {
        " [keybindings] "
    } else {
        ""
    };
    let block = app
        .theme
        .modal()
        .title(app.theme.heading(" Keys "))
        .title_top(
            Line::from(config_hint)
                .style(app.theme.subtle())
                .right_aligned(),
        )
        .title_bottom(footer.line.clone())
        .border_style(Style::new().fg(app.theme.accent));
    let inner = block.inner(area);
    f.render_widget(block, area);
    for (i, lines) in columns.into_iter().enumerate() {
        let x = inner.x + i as u16 * (width + GAP);
        f.render_widget(
            Paragraph::new(lines).scroll((app.help.scroll, 0)),
            Rect::new(x, inner.y, width, inner.height),
        );
    }
    app.hits.overlay(area, Modal::Help);
    footer.record_title(&mut app.hits, area, area.bottom().saturating_sub(1));
}

fn column(
    rows: impl Iterator<Item = &'static Row>,
    app: &App,
    width: u16,
    key_width: usize,
) -> Vec<Line<'static>> {
    let name_width = ACTIONS
        .iter()
        .map(|(_, name)| name.len())
        .max()
        .unwrap_or_default();
    let name_at = usize::from(width).saturating_sub(name_width + 1);
    let mut lines = Vec::new();
    for row in rows {
        let (keys, what, name) = match *row {
            Row::Group(title) => {
                if !lines.is_empty() {
                    lines.push(Line::default());
                }
                lines.push(app.theme.heading(format!(" {title}")));
                continue;
            }
            Row::Act(action, what) => (app.keymap.action_labels(action), what, action_name(action)),
            Row::Fixed(keys, what) => (keys.to_string(), what, ""),
        };
        let keys = if keys.is_empty() { "unbound" } else { &keys };
        let mut key_field = pad_right(keys, key_width);
        let name_cells = if name.is_empty() { 0 } else { name.len() + 2 };
        if key_field.width() + 2 + what.width() + name_cells > usize::from(width) {
            // Give long bindings their own line so the description and
            // config name can still sit together beneath them.
            for mut line in wrap_text(keys, width.saturating_sub(2), Style::new().bold()) {
                line.spans.insert(0, Span::raw(" "));
                lines.push(line);
            }
            key_field.clear();
        }
        let mut line = Line::from(vec![
            Span::styled(format!(" {key_field} "), Style::new().bold()),
            Span::raw(what),
        ]);
        if !name.is_empty() {
            line.push_span(" ".repeat(name_at.saturating_sub(line.width()).max(2)));
            line.push_span(Span::styled(name, app.theme.subtle()));
        }
        if line.width() <= width as usize {
            lines.push(line);
        } else {
            lines.extend(wrap_text(what, width, Style::default()));
            lines.extend(wrap_text(name, width, app.theme.subtle()));
        }
    }
    lines
}
