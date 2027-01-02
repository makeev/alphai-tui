use crossterm::event::KeyCode;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use unicode_width::UnicodeWidthStr;

use crate::app::{
    App, CandleBody, NewsLayout, SettingsRow, SettingsState, SummaryLayout, SummaryStart,
    settings_rows,
};
use crate::config::{ALPHAI_KEY_FIELD, Config, KeyField};
use crate::source::extended::{Coverage, ExtendedSource, Provider};
use crate::source::registry::{self, SourceInfo};
use crate::source::{alpaca_keys, extended_provider};
use crate::theme::Panels;
use crate::ui::hits::{Modal, Press, SettingHit};
use crate::ui::marked::{self, Marked, hint_line, record_lines};
use crate::ui::{VIEWS, centered, keycap, view_digit};

const WIDTH: u16 = 76;

/// Label column: fits "Pre/after hours" and a gap.
const LABEL: usize = 17;

/// The cursor's column ahead of the label.
const MARKER: u16 = 2;

/// A choice's left arrow and the space after it.
const ARROW: u16 = 2;

/// Lines kept for the description of the row under the cursor.
const DESCRIPTION: usize = 3;

/// Modal overlay drawn on top of whatever view is active.
///
/// Rows come in sections, and the box ends with a description of the row
/// under the cursor: what it does, what each choice means, what it costs.
/// Hints and the description read the choices on screen (the config Save
/// would write), not the running source, so they answer before Save.
pub fn render(f: &mut Frame, app: &mut App) {
    let draft = app.settings_merged_config();
    let width = WIDTH.min(f.area().width.saturating_sub(2));
    let inner = usize::from(width.saturating_sub(2));
    let room = usize::from(f.area().height.saturating_sub(4));
    // A short terminal sheds the extras one step at a time (see `Fit`), so
    // the rows and the description of the one under the cursor go last.
    let mut form = build(app, &draft, inner, Fit::Roomy);
    for fit in [Fit::Tight, Fit::Tighter, Fit::Tightest] {
        if form.lines.len() <= room {
            break;
        }
        form = build(app, &draft, inner, fit);
    }
    let area = centered(f.area(), width, form.lines.len() as u16 + 2);
    f.render_widget(Clear, area);
    // The way out stays on the frame: a click outside must not close a form
    // with text in it, and the keys help is the first line to go.
    let plate = keycap::key_style(&app.theme);
    let word = if app.settings.editing {
        "cancel"
    } else {
        "close"
    };
    let mut out = hint_line(&[("esc", word, Some(Press::ESC))], plate, &app.theme);
    out.push(" ", app.theme.subtle());
    let block = app
        .theme
        .modal()
        .title(app.theme.heading(" Settings "))
        .title_top(out.line.clone().right_aligned())
        .border_style(Style::new().fg(app.theme.accent));
    let body = block.inner(area);
    // Even the compact form can outgrow a small pane.
    let selected_line = form
        .parts
        .iter()
        .find(|part| part.hit.0 == app.settings.cursor)
        .map_or(0, |part| part.line);
    let scroll = selected_line.saturating_sub(usize::from(body.height).saturating_sub(1));
    let lines: Vec<Line> = form.lines.iter().map(|l| l.line.clone()).collect();
    f.render_widget(
        Paragraph::new(lines)
            .block(block)
            .scroll((scroll as u16, 0)),
        area,
    );
    app.hits.overlay(area, Modal::Settings);
    out.record_right(&mut app.hits, area, area.y);
    record_lines(&mut app.hits, &form.lines, body, scroll as u16);
    for part in form.parts {
        let Some(row) = part.line.checked_sub(scroll) else {
            continue;
        };
        let on_screen = Rect::new(
            body.x.saturating_add(part.x),
            body.y.saturating_add(row as u16),
            part.width,
            1,
        )
        .intersection(body);
        if !on_screen.is_empty() {
            app.hits.settings.push((on_screen, part.hit));
        }
    }
}

/// The box's lines, and which of them are rows: section headings, blank
/// lines and the rate note sit between rows, so the mouse cannot count.
#[derive(Default)]
struct Form {
    lines: Vec<Marked>,
    parts: Vec<Part>,
}

/// Cells of one line that belong to a row: the whole line first, then the
/// parts of its value.
struct Part {
    line: usize,
    x: u16,
    width: u16,
    hit: SettingHit,
}

/// How much a short terminal leaves out, least to most.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Fit {
    Roomy,
    /// No blank lines between sections: the headings keep them apart.
    Tight,
    /// No config path, and no blank line above the keys help.
    Tighter,
    /// Nor the keys help, the blank above Save or the rule above the
    /// description, which is only as long as it is. At 80x24 the box then
    /// scrolls with the cursor for its last rows.
    Tightest,
}

/// Every line of the box, wrapped to `inner` columns by hand so the box is
/// exactly as tall as its content.
fn build(app: &App, draft: &Config, inner: usize, fit: Fit) -> Form {
    let s = &app.settings;
    let theme = &app.theme;
    let Form {
        mut lines,
        mut parts,
    } = Form::default();
    let info = source_info(s);
    for (i, row) in settings_rows().iter().enumerate() {
        let selected = s.cursor == i;
        let marker = if selected { "▶ " } else { "  " };
        if let Some((title, note)) = row.section() {
            if fit == Fit::Roomy && i > 0 {
                lines.push(Marked::default());
            }
            let mut heading = theme.heading(title);
            if !note.is_empty() {
                heading.push_span(Span::styled(format!(" · {note}"), theme.subtle()));
            }
            lines.push(heading.into());
        }
        if let SettingsRow::Save = row {
            if fit < Fit::Tightest {
                lines.push(Marked::default());
            }
            let style = if selected {
                theme.selected()
            } else {
                Style::new()
            };
            const SAVE: &str = "[ Save and close ]";
            for (x, width, key) in [
                (0, inner as u16, None),
                (MARKER, SAVE.len() as u16, Some(KeyCode::Enter)),
            ] {
                parts.push(Part {
                    line: lines.len(),
                    x,
                    width,
                    hit: (i, key),
                });
            }
            lines.push(Line::from(vec![Span::raw(marker), Span::styled(SAVE, style)]).into());
            continue;
        }
        let (label, value, hint) = row_text(s, draft, info, i, *row);
        let value_style = if selected && s.editing {
            Style::new().fg(theme.warn)
        } else if selected {
            theme.selected()
        } else {
            Style::new()
        };
        let hint_style = match hint {
            Hint::Plain(_) => theme.subtle(),
            Hint::Warn(_) => Style::new().fg(theme.warn),
        };
        // A field takes a click anywhere on its row; a choice steps back on
        // its left arrow and forward on the rest of the value, and its label
        // only takes the cursor.
        let field = matches!(row, SettingsRow::Key(_) | SettingsRow::PollEvery);
        let at = MARKER + label.width().max(LABEL) as u16;
        let width = value.width() as u16;
        let mut clicks = vec![(0, inner as u16, field.then_some(KeyCode::Enter))];
        if !field {
            clicks.push((at, ARROW, Some(KeyCode::Left)));
            clicks.push((at + ARROW, width - ARROW, Some(KeyCode::Right)));
        }
        parts.extend(clicks.into_iter().map(|(x, width, key)| Part {
            line: lines.len(),
            x,
            width,
            hit: (i, key),
        }));
        let mut line = Marked::from(Line::from(vec![
            Span::raw(marker),
            Span::styled(format!("{label:<LABEL$}"), Style::new().bold()),
            Span::styled(value, value_style),
            Span::raw(" "),
        ]));
        line.push_copy(&hint.text(), hint_style, theme);
        lines.push(line);
        // The interval only means something against the watchlist length:
        // spell out the budget it lands on when it overruns the plan.
        if let SettingsRow::PollEvery = row
            && let Some(note) = rate_note(s, draft, app.symbols.len())
        {
            for part in wrap(&note, inner.saturating_sub(4)) {
                let style = Style::new().fg(theme.warn);
                lines.push(Line::styled(format!("    {part}"), style).into());
            }
        }
    }

    if fit < Fit::Tightest {
        lines.push(Line::styled("─".repeat(inner), theme.faint()).into());
    }
    let row = settings_rows()[s.cursor.min(settings_rows().len() - 1)];
    let mut about = wrap(&describe(s, info, row), inner.saturating_sub(2));
    // A fixed height, so the box holds still as the cursor moves.
    if fit < Fit::Tightest {
        about.resize(about.len().max(DESCRIPTION), String::new());
    }
    for part in about {
        lines.push(Marked::copy(&format!(" {part}"), Style::new(), theme));
    }
    if let Some(msg) = &s.message {
        for part in wrap(msg, inner.saturating_sub(2)) {
            let style = Style::new().fg(theme.error);
            lines.push(Line::styled(format!(" {part}"), style).into());
        }
    }
    if fit < Fit::Tighter {
        lines.push(Marked::default());
    }
    if fit < Fit::Tightest {
        lines.push(hint_line(
            keys_help(s.editing),
            keycap::key_style(theme),
            theme,
        ));
    }
    if let Some(p) = app.config_path.as_ref().filter(|_| fit < Fit::Tighter) {
        let path = format!("config: {}", tilde(&p.display().to_string()));
        for part in chunks(&path, inner.saturating_sub(2)) {
            lines.push(Line::styled(format!(" {part}"), theme.subtle()).into());
        }
    }
    Form { lines, parts }
}

/// The keys of the form, and of a field in it while it takes text. The box
/// and the footer list the same ones.
pub(super) fn keys_help(editing: bool) -> &'static [marked::Hint<'static>] {
    if editing {
        &[
            ("enter", "apply", Some(Press::ENTER)),
            ("ctrl-u", "clear", Some(Press::CLEAR)),
            ("esc", "cancel", Some(Press::ESC)),
        ]
    } else {
        &[
            ("↑↓", "move", None),
            ("←→", "change", None),
            ("enter", "edit/save", Some(Press::ENTER)),
            ("esc", "close", Some(Press::ESC)),
        ]
    }
}

/// The text beside a value: a plain note, or one that needs acting on.
enum Hint {
    Plain(String),
    Warn(String),
}

impl Hint {
    fn text(self) -> String {
        match self {
            Self::Plain(t) | Self::Warn(t) => t,
        }
    }
}

/// Label, value and hint of one row.
fn row_text(
    s: &SettingsState,
    draft: &Config,
    info: &'static SourceInfo,
    i: usize,
    row: SettingsRow,
) -> (&'static str, String, Hint) {
    match row {
        SettingsRow::SourceChoice => (
            "Source",
            format!("‹ {} ›", s.source_choice),
            Hint::Plain(info.hint.to_string()),
        ),
        SettingsRow::ExtendedSource => (
            "Pre/after hours",
            format!("‹ {} ›", s.extended_choice.name()),
            extended_hint(s.extended_choice, draft, info),
        ),
        SettingsRow::PollEvery => (
            "Poll every",
            if s.cursor == i && s.editing {
                format!("{}▏", s.input)
            } else {
                format!("{}s", s.every_input)
            },
            Hint::Plain("seconds, 2 or more".to_string()),
        ),
        SettingsRow::Key(field) => {
            let stored = s
                .key_values
                .get(field.config_name)
                .map_or("", String::as_str);
            (
                field.label,
                field_value(s, i, stored),
                key_hint(field, stored, draft, info),
            )
        }
        SettingsRow::NewsOpen => (
            "Enter opens",
            format!("‹ {} ›", s.news_open_choice),
            Hint::Plain(news_open_hint(s.news_open_choice.as_str())),
        ),
        SettingsRow::NewsLayout => (
            "Layout",
            format!("‹ {} ›", s.news_layout_choice.name()),
            Hint::Plain(news_layout_hint(s.news_layout_choice)),
        ),
        SettingsRow::CollapseNews => (
            "Collapse news",
            format!("‹ {} ›", if s.collapse_news_choice { "on" } else { "off" }),
            Hint::Plain("one row per story in ticker and market news".to_string()),
        ),
        SettingsRow::DefaultView => {
            let i = s.default_view_choice;
            (
                "Default view",
                format!("‹ {}:{} ›", view_digit(i), VIEWS[i].title()),
                Hint::Plain("opens on the next launch".into()),
            )
        }
        SettingsRow::SummaryOpens => (
            "Summary opens",
            format!("‹ {} ›", s.summary_choice.name()),
            Hint::Plain(
                match s.summary_choice {
                    SummaryStart::Auto => "brief beside charts on wide screens",
                    SummaryStart::Layout(SummaryLayout::Cards) => "one chart per ticker",
                    SummaryStart::Layout(SummaryLayout::Heatmap) => "the day's moves by ticker",
                    SummaryStart::Layout(SummaryLayout::Compare) => "all tickers on one chart",
                    SummaryStart::Brief => "always open, with charts on wide screens",
                }
                .into(),
            ),
        ),
        SettingsRow::Borders => (
            "Panels",
            format!("‹ {} ›", s.borders_choice.name()),
            Hint::Plain(
                match s.borders_choice {
                    Panels::Surface => "tinted panels, no frame lines",
                    Panels::Lines(_) => "frame lines around every panel",
                }
                .to_string(),
            ),
        ),
        SettingsRow::ThemeChoice => (
            "Theme",
            format!("‹ {} ›", s.theme_choice),
            Hint::Plain("color preset; } / { cycle it anywhere".to_string()),
        ),
        SettingsRow::Candles => (
            "Candles",
            format!("‹ {} ›", s.candles_choice.name()),
            Hint::Plain(
                match s.candles_choice {
                    CandleBody::Thick => "block bodies",
                    CandleBody::Thin => "line bodies, short wicks stay visible",
                }
                .to_string(),
            ),
        ),
        SettingsRow::Animations => (
            "Animations",
            format!("‹ {} ›", if s.animations_choice { "on" } else { "off" }),
            Hint::Plain("price pulses and refresh activity".to_string()),
        ),
        SettingsRow::Mouse => (
            "Mouse",
            format!("‹ {} ›", if s.mouse_choice { "on" } else { "off" }),
            Hint::Plain("click and scroll; off selects text as usual".to_string()),
        ),
        SettingsRow::Save => unreachable!("drawn as a button"),
    }
}

/// The source on screen; an unknown name reads as the keyless default,
/// which is what Save would fall back to.
fn source_info(s: &SettingsState) -> &'static SourceInfo {
    registry::find(&s.source_choice).unwrap_or(&registry::SOURCES[0])
}

/// What the pre/after hours choice comes to under the source on screen.
fn extended_hint(choice: ExtendedSource, draft: &Config, info: &SourceInfo) -> Hint {
    if choice == ExtendedSource::Alpaca && alpaca_keys(draft).is_none() {
        return Hint::Warn("needs the Alpaca keys below".to_string());
    }
    Hint::Plain(match extended_provider(info, draft) {
        Provider::Sip { .. } => "→ Alpaca SIP, all exchanges, 15 min late".to_string(),
        Provider::Yahoo => "→ Yahoo, all exchanges".to_string(),
        Provider::Own => match (info.coverage)() {
            Coverage::Market => format!("→ {}'s own, all exchanges", info.id),
            Coverage::Venue => format!("→ {}'s own, IEX only", info.id),
            Coverage::Nothing => format!("→ none, {} has no pre/after hours", info.id),
        },
    })
}

/// The longer text under the rows, for the row under the cursor.
fn describe(s: &SettingsState, info: &SourceInfo, row: SettingsRow) -> String {
    match row {
        SettingsRow::SourceChoice => format!("{}: {}", info.id, info.about),
        SettingsRow::ExtendedSource => match s.extended_choice {
            ExtendedSource::Auto => {
                "Whole-market prints when the price source sees one exchange or none: \
                 Alpaca SIP when its keys are set, with Yahoo as backup, otherwise Yahoo. \
                 Sources that see every exchange keep their own."
            }
            ExtendedSource::Same => {
                "Only what the price source reports, no extra requests. On IEX sources \
                 (tiingo, alpaca) that is one exchange: before the open a thin stock may \
                 show a single stale trade."
            }
            ExtendedSource::Alpaca => {
                "Alpaca's consolidated tape: every exchange, 15 minutes late, about 2 \
                 requests a minute per ticker on the Alpaca key. No Yahoo backup."
            }
            ExtendedSource::Yahoo => {
                "Yahoo: every exchange, no key, about 1 request a minute per ticker. \
                 Yahoo blocks an IP that asks too often, and pre/after hours stop for \
                 tens of minutes."
            }
        }
        .to_string(),
        SettingsRow::PollEvery => "How often quotes and candles refresh; Save applies it at once. \
             Every poll costs requests per ticker, so a long watchlist on a keyed plan \
             wants a longer interval."
            .to_string(),
        SettingsRow::Key(field) if field.config_name == ALPHAI_KEY_FIELD.config_name => format!(
            "Opens the News, Insider, Earnings, Calendar and Radar views. Free at \
             alphai.io/developers. Prices and charts work without it. {} in the \
             environment wins over this.",
            field.env_var
        ),
        SettingsRow::Key(field) => {
            let owner = key_owner(field);
            let tape = if owner.is_some_and(|o| o.id == "alpaca") {
                ", and for whole-market pre/after hours under any source"
            } else {
                ""
            };
            format!(
                "Optional: only for {} as the Source above, instead of {}{tape}. {} {} in \
                 the environment wins over this.",
                owner.map_or("its source", |o| o.id),
                registry::SOURCES[0].id,
                owner.map_or("", |o| o.signup),
                field.env_var
            )
        }
        SettingsRow::NewsOpen => "Where Enter takes a news article: its page on alphai.io, with \
             the AlphAI analysis, or the site that published it."
            .to_string(),
        SettingsRow::NewsLayout => "How the News view splits: chart over the list, list over the \
             card, or list beside the card. x cycles it anywhere; the view behind this box \
             shows it live."
            .to_string(),
        SettingsRow::CollapseNews => "On shows one representative article per story in ticker \
             and market news. Off shows every article, including reprints. Save refreshes \
             the news feed; trending stays grouped."
            .to_string(),
        SettingsRow::DefaultView => "Choose the first tab you see when you start the app. \
             For Morning Brief, pick Summary here and brief on the next row."
            .to_string(),
        SettingsRow::SummaryOpens => "Auto shows the brief beside charts on wide screens with an \
             AlphAI key. Each fresh brief sends up to 100 symbols in one request. Choose cards \
             to open charts alone."
            .to_string(),
        SettingsRow::Borders => "rounded and plain draw frame lines around panels; none tints \
             the panels instead and draws no lines. The view behind this box shows it live."
            .to_string(),
        SettingsRow::ThemeChoice => "Color preset, previewed live. } and { cycle it anywhere; \
             single colors can be set under [theme] in the config file."
            .to_string(),
        SettingsRow::Candles => "thick draws candle bodies as blocks. thin draws a heavy line \
             for the body and a light one for the wick, so a wick that ends in the same cell \
             as the body stays visible. The chart behind this box shows it live."
            .to_string(),
        SettingsRow::Animations => "Price color fades and a refresh spinner. \
             Off keeps a steady * while requests run. Applies live; Save remembers it."
            .to_string(),
        SettingsRow::Mouse => "On, clicks pick views, tickers and rows and the wheel scrolls \
             lists and cards. Off hands the mouse back to the terminal, which then selects \
             text as usual. M toggles it anywhere; Save remembers it."
            .to_string(),
        SettingsRow::Save => "Writes everything above, and the watchlist on screen, to the \
             config file and applies it. Esc closes without writing."
            .to_string(),
    }
}

/// The source a credential belongs to.
fn key_owner(field: &KeyField) -> Option<&'static SourceInfo> {
    registry::SOURCES.iter().find(|s| {
        s.key_fields
            .iter()
            .any(|f| f.config_name == field.config_name)
    })
}

/// Beside a credential: an env override wins; otherwise what the choices
/// on screen use it for, or where to get one while it is empty.
fn key_hint(field: &KeyField, stored: &str, draft: &Config, info: &SourceInfo) -> Hint {
    let env = env_hint(field.env_var);
    if !env.is_empty() {
        return Hint::Plain(env);
    }
    if field.config_name == ALPHAI_KEY_FIELD.config_name {
        return Hint::Plain(if stored.trim().is_empty() {
            "get free on alphai.io/developers".into()
        } else {
            "news, insider, earnings".into()
        });
    }
    let owner = key_owner(field);
    let mut uses = Vec::new();
    if owner.is_some_and(|o| o.id == info.id) {
        uses.push("prices");
    }
    if owner.is_some_and(|o| o.id == "alpaca")
        && matches!(extended_provider(info, draft), Provider::Sip { .. })
    {
        uses.push("pre/after hours");
    }
    match (uses.is_empty(), stored.trim().is_empty()) {
        (false, true) => Hint::Warn(format!("needed for {}", uses.join(" and "))),
        (false, false) => Hint::Plain(format!("used for {}", uses.join(" and "))),
        (true, true) => Hint::Plain(format!("optional: {}", owner.map_or("", |o| o.gives))),
        (true, false) => Hint::Plain(format!("saved, not used by {}", info.id)),
    }
}

fn news_layout_hint(layout: NewsLayout) -> String {
    match layout {
        NewsLayout::Chart => "chart over the list; x cycles it",
        NewsLayout::Side => "list beside the card; x cycles it",
        NewsLayout::Stacked => "list over the card; x cycles it",
    }
    .to_string()
}

/// The request budget the settings on screen would land on: the source
/// picker and the interval buffer rather than the running poller, so the
/// warning appears before Save applies the change.
fn rate_note(s: &SettingsState, draft: &Config, symbols: usize) -> Option<String> {
    let info = registry::find(&s.source_choice)?;
    let every = s.every_input.trim().parse::<u64>().ok()?;
    let sip = matches!(extended_provider(info, draft), Provider::Sip { .. });
    registry::rate_warning(info, symbols, every.max(2), sip)
}

/// Keep the cursor visible even for a long paste. Never draw the input.
pub(super) fn masked_input(input: &str) -> String {
    "•".repeat(input.chars().take(24).count())
}

fn field_value(s: &SettingsState, row: usize, stored: &str) -> String {
    if s.cursor == row && s.editing {
        format!("{}▏", masked_input(&s.input))
    } else {
        mask(stored)
    }
}

pub fn mask(key: &str) -> String {
    let key = key.trim();
    if key.is_empty() {
        return "(not set)".into();
    }
    if key.chars().count() <= 10 {
        return "••••••".into();
    }
    let start: String = key.chars().take(6).collect();
    let end: String = key.chars().skip(key.chars().count() - 4).collect();
    format!("{start}…{end}")
}

fn news_open_hint(choice: &str) -> String {
    match choice {
        "original" => "enter opens the source site".into(),
        _ => "enter opens the article page on alphai.io".into(),
    }
}

fn env_hint(var: &str) -> String {
    if std::env::var(var).is_ok_and(|v| !v.trim().is_empty()) {
        format!("(env {var} overrides this)")
    } else {
        String::new()
    }
}

/// Greedy word wrap to `width` columns.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(10);
    let mut out = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let len = line.chars().count();
        if len > 0 && len + 1 + word.chars().count() > width {
            out.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        out.push(line);
    }
    out
}

/// A path has no spaces to wrap at: cut it every `width` columns.
fn chunks(text: &str, width: usize) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    chars
        .chunks(width.max(10))
        .map(|c| c.iter().collect())
        .collect()
}

fn tilde(path: &str) -> String {
    match dirs::home_dir() {
        Some(h) => path.replacen(&h.display().to_string(), "~", 1),
        None => path.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::{chunks, mask, wrap};

    #[test]
    fn masks_keys() {
        assert_eq!(mask(""), "(not set)");
        assert_eq!(mask("short"), "••••••");
        assert_eq!(mask("ak_live_abcdefgh1234"), "ak_liv…1234");
    }

    #[test]
    fn wraps_at_words_and_cuts_paths() {
        assert_eq!(
            wrap("one two three four five six", 13),
            vec!["one two three", "four five six"]
        );
        assert_eq!(wrap("", 20), Vec::<String>::new());
        assert_eq!(chunks("abcdefghijkl", 10), vec!["abcdefghij", "kl"]);
    }
}
