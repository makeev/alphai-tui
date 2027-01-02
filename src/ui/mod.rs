pub mod alerts;
pub mod article;
pub mod bigtext;
mod brief;
mod brief_chart;
pub mod calendar;
pub mod categories;
pub mod chart;
pub mod desk;
pub mod earnings;
pub mod help;
pub mod hits;
pub mod insider;
pub mod insider_chart;
pub mod keycap;
pub mod marked;
pub mod news;
pub mod news_marks;
pub mod overview;
pub mod portfolio;
pub mod prompt;
pub mod radar;
pub mod rail;
pub mod settings;
pub mod split;
pub mod summary;
pub mod table;
pub mod ticker_search;
mod time_axis;

use crossterm::event::KeyCode;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::app::{App, FeedKind, PromptKind};
use crate::keymap::Action;

/// Stable identity of a display mode, decoupled from its position in the
/// tab order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewId {
    Split,
    News,
    Table,
    Chart,
    Insider,
    Earnings,
    Summary,
    Portfolio,
    Calendar,
    Radar,
}

/// One footer hint: the keys of `actions` (looked up in the live keymap so
/// the footer always shows what is actually bound) plus a short label.
/// `fixed` names keys outside the keymap (the positional digits).
pub struct Hint {
    pub actions: &'static [Action],
    pub fixed: &'static str,
    pub label: &'static str,
}

impl Hint {
    pub const fn act(actions: &'static [Action], label: &'static str) -> Self {
        Self {
            actions,
            fixed: "",
            label,
        }
    }

    pub const fn fixed(fixed: &'static str, label: &'static str) -> Self {
        Self {
            actions: &[],
            fixed,
            label,
        }
    }
}

/// Footer hints of views that only navigate the watchlist (the trait
/// default; Table uses it as is).
pub static DEFAULT_HINTS: &[Hint] = &[
    Hint::act(&[Action::Quit], "quit"),
    Hint::fixed("tab/0-9", "view"),
    Hint::act(&[Action::Up, Action::Down], "select"),
    Hint::act(&[Action::PriceAlert], "alert"),
    Hint::act(&[Action::AddTicker], "add"),
    Hint::act(&[Action::FindTicker], "find"),
    Hint::act(&[Action::NextPreset], "preset"),
    Hint::act(&[Action::Refresh], "refresh"),
    Hint::act(&[Action::Settings], "settings"),
    Hint::act(&[Action::Help], "help"),
];

/// A display mode. Views are stateless renderers: all mutable state
/// (selection, scroll) lives in `App`, so adding a view is a unit struct, a
/// `ViewId` variant and one entry in `VIEWS`. The capability methods drive
/// key handling and the demand-driven AlphAI fetch centrally in `App`: a
/// view declares what it shows and never fetches anything itself.
pub trait View: Sync {
    fn id(&self) -> ViewId;
    fn title(&self) -> &'static str;

    /// The title in a header with no room for the full ones.
    fn short_title(&self) -> &'static str {
        self.title()
    }

    /// Footer hints while this view is active; keys render from the keymap.
    fn hints(&self) -> &'static [Hint] {
        DEFAULT_HINTS
    }

    /// The hints for the view's current mode; a view with modes (the
    /// Insider view's people) overrides this, the rest keep `hints`.
    fn hints_for(&self, _app: &App) -> &'static [Hint] {
        self.hints()
    }

    /// The AlphAI feed to keep fresh while this view is visible (drives
    /// the demand-driven fetch, TTL refresh and the r retry). The
    /// request-budget guards stay in `App`.
    fn feed_shown(&self) -> Option<FeedKind> {
        None
    }

    /// True when ↑↓/jk drive the article list (with j paging the feed at
    /// the last row) instead of the watchlist selection.
    fn navigates_articles(&self) -> bool {
        false
    }

    /// True when the chart option keys (c, m, i) apply.
    fn has_chart_panel(&self) -> bool {
        false
    }

    /// True when this view shows the selected ticker's earnings read, which
    /// is fetched per ticker on its own long TTL rather than as a feed.
    fn shows_earnings(&self) -> bool {
        false
    }

    /// The watchlist agenda and its paced report-date sweep.
    fn shows_calendar(&self) -> bool {
        false
    }

    /// The news activity of the market or the watchlist, one reading for
    /// the whole list.
    fn shows_radar(&self) -> bool {
        false
    }

    /// Split only needs a key for its news strip. These views need one
    /// for the whole body, including their list controls.
    fn requires_alphai(&self) -> bool {
        self.navigates_articles()
            || self.shows_earnings()
            || self.shows_calendar()
            || self.shows_radar()
    }

    fn render(&self, f: &mut Frame, area: Rect, app: &mut App);
}

/// Register new display modes here. Order defines the tab cycle and the
/// digits: 1 to 9, then 0 for the tenth, the way the keys sit in a row.
pub static VIEWS: [&dyn View; 10] = [
    &split::SplitView,
    &news::NewsView,
    &table::TableView,
    &chart::ChartView,
    &insider::InsiderView,
    &earnings::EarningsView,
    // Appended rather than slotted next to Table: the array order is the
    // tab cycle and the 1-9 hotkeys, so inserting one would renumber every
    // view behind it and break the muscle memory of anyone using them.
    &summary::SummaryView,
    &portfolio::PortfolioView,
    &calendar::CalendarView,
    &radar::RadarView,
];

/// The digit that opens the view at `idx`.
pub fn view_digit(idx: usize) -> usize {
    (idx + 1) % 10
}

/// Index of a view in `VIEWS`. Every `ViewId` is registered exactly once
/// (the tests enforce it), so this is total.
pub fn view_index(id: ViewId) -> usize {
    VIEWS
        .iter()
        .position(|v| v.id() == id)
        .unwrap_or_else(|| panic!("view {id:?} is not registered in VIEWS"))
}

pub fn draw(f: &mut Frame, app: &mut App) {
    // Paint the whole canvas, including chrome and empty space. Presets
    // must stay coherent when the terminal uses a different palette.
    let area = f.area();
    f.buffer_mut().set_style(area, app.theme.base());
    // The mouse reads what this frame draws, nothing older.
    app.hits = hits::Hits::default();
    // Before rows are built, so the hovered row renders without its unseen
    // marker on this very frame.
    app.mark_selected_seen();
    // The quote rail takes a row from the body in every view, so the
    // selected price is on screen even where the view itself has no room
    // for one (News, Insider, Earnings). Off via `[ui] quote_rail`, and
    // dropped on a terminal too short to spare the row.
    let rail_h = u16::from(rail::visible(app, f.area().height));
    // Bare mode (z) hands the header's and footer's rows to the view: in a
    // tmux pane the window name and the key hints are chrome the pane can
    // spare, while the rail keeps the ticker and its price on screen.
    let chrome_h = u16::from(!app.bare);
    let [header, rail_area, body, footer] = Layout::vertical([
        Constraint::Length(chrome_h),
        Constraint::Length(rail_h),
        Constraint::Min(0),
        Constraint::Length(chrome_h),
    ])
    .areas(f.area());

    if app.view_id() == ViewId::Summary {
        app.resolve_summary_start(summary::sidebar_fits(body));
    }
    if chrome_h > 0 {
        let (line, pills, buttons) = header_line(app, header);
        f.render_widget(line, header);
        app.hits.pills = pills;
        app.hits.buttons.extend(buttons);
    }
    if rail_h > 0 {
        rail::render(f, rail_area, app);
    }
    app.article_overlay.inline = false;
    let view = VIEWS[app.view_idx];
    if !app.alphai_enabled && view.requires_alphai() {
        news::render_connect(f, body, app, view.title());
    } else {
        view.render(f, body, app);
    }
    if chrome_h > 0 {
        render_footer(f, footer, app);
    }
    if app.article_overlay.open && !app.article_overlay.inline {
        article::render(f, app);
    }
    if app.calendar_overlay.is_some() {
        calendar::render_overlay(f, app);
    }
    if app.help.open {
        help::render(f, app);
    }
    if app.category_picker.open {
        categories::render(f, app);
    }
    if app.settings.open {
        settings::render(f, app);
    }
    if app.prompt.open {
        prompt::render(f, app);
    }
    if app.ticker_search.open {
        ticker_search::render(f, app);
    }
    alerts::render_banner(f, app);
}

/// Cut to display cells, preserving grapheme clusters (wide characters,
/// combining accents and joined emoji). Zero still means no known limit.
pub(crate) fn ellipsize(text: &str, width: usize) -> String {
    if width == 0 || text.width() <= width {
        return text.to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    for grapheme in text.graphemes(true) {
        let cells = grapheme.width();
        if used + cells > width - 1 {
            break;
        }
        out.push_str(grapheme);
        used += cells;
    }
    out.push('…');
    out
}

/// Reserve cells without truncating a meaningful price or label.
pub(crate) fn pad_right(text: &str, width: usize) -> String {
    format!("{text}{}", " ".repeat(width.saturating_sub(text.width())))
}

/// Wrap to display cells so a scrollable panel can measure its content.
/// A long word can break across lines, but a grapheme stays together.
fn wrap_text(text: &str, width: u16, style: Style) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut used = 0;
    for word in text.split_whitespace() {
        let word_width = Span::raw(word).width();
        if !line.is_empty() && used + 1 + word_width > width as usize {
            lines.push(Line::from(std::mem::take(&mut line)).style(style));
            used = 0;
        }
        if !line.is_empty() {
            line.push(' ');
            used += 1;
        }
        for grapheme in word.graphemes(true) {
            let size = Span::raw(grapheme).width();
            if used + size > width as usize && !line.is_empty() {
                lines.push(Line::from(std::mem::take(&mut line)).style(style));
                used = 0;
            }
            line.push_str(grapheme);
            used += size;
        }
    }
    if !line.is_empty() {
        lines.push(Line::from(line).style(style));
    }
    lines
}

/// Centered modal rect used by the settings and article overlays.
pub(crate) fn centered(r: Rect, width: u16, height: u16) -> Rect {
    let w = width.min(r.width.saturating_sub(2));
    let h = height.min(r.height.saturating_sub(2));
    Rect {
        x: r.x + (r.width.saturating_sub(w)) / 2,
        y: r.y + (r.height.saturating_sub(h)) / 2,
        width: w,
        height: h,
    }
}

/// The header, plus where each view pill landed for the mouse.
/// What the header draws: the line, the view pills by index, and the
/// keycaps on its right end a click presses.
type Header = (
    Paragraph<'static>,
    Vec<(Rect, usize)>,
    Vec<(Rect, hits::Button)>,
);

/// How the header names the views it has room for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Names {
    Full,
    Short,
    Digits,
}

fn header_line(app: &App, area: Rect) -> Header {
    let width = area.width as usize;
    let theme = &app.theme;
    // The view pills: named, named short, or by number only. The active
    // one always has its full name.
    let views = |names: Names| {
        let mut spans = vec![Span::styled(
            " alphai-tui ",
            Style::new().bold().fg(theme.accent),
        )];
        let mut pills = Vec::new();
        for (i, view) in VIEWS.iter().enumerate() {
            let active = i == app.view_idx;
            let style = if active {
                Style::new().fg(theme.accent_text).bg(theme.accent)
            } else {
                theme.subtle()
            };
            let digit = view_digit(i);
            let label = match names {
                Names::Digits if !active && width < 80 => format!(" {digit}"),
                Names::Digits if !active => format!(" {digit} "),
                Names::Short if !active => format!(" {digit}:{} ", view.short_title()),
                _ => format!(" {digit}:{} ", view.title()),
            };
            let x = spans.iter().map(Span::width).sum::<usize>() as u16;
            let w = Span::raw(&label).width() as u16;
            pills.push((Rect::new(area.x.saturating_add(x), area.y, w, 1), i));
            spans.push(Span::styled(label, style));
        }
        (spans, pills)
    };
    // Key presence is known before the first response. The settings and
    // help buttons keep their space even when the status has to go.
    let source = if app.hide_source {
        format!(" {}", app.refresh_marker())
    } else {
        format!(" · {} {}", app.source_name, app.refresh_marker())
    };
    let settings = app.keymap.labels(&[Action::Settings]);
    let help = app.keymap.labels(&[Action::Help]);
    let status = |keys: Option<bool>, with_state: bool| {
        let mut spans = Vec::new();
        let mut pills = keycap::Pills::new();
        let state = match (with_state, app.alphai_enabled) {
            (false, _) => "",
            (true, true) => " · alphai: key set",
            (true, false) => " · alphai: no key",
        };
        spans.push(Span::styled(format!("{source}{state}"), theme.subtle()));
        if let Some(words) = keys {
            for (key, action, word) in [
                (&settings, Action::Settings, "settings"),
                (&help, Action::Help, "help"),
            ] {
                if key.is_empty() {
                    continue;
                }
                let button = Some(hits::Button::Key(action));
                spans.push(Span::raw(" "));
                let cap = format!(" {} ", keycap::label(key));
                let style = keycap::cap_style(theme);
                keycap::push_pill(&mut spans, &mut pills, cap, style, button);
                if words {
                    let word = format!(" {word}");
                    keycap::push_pill(&mut spans, &mut pills, word, theme.subtle(), button);
                }
            }
            spans.push(Span::raw(" "));
        }
        (spans, pills)
    };
    let forms = [
        (Names::Full, Some(true), true),
        (Names::Full, Some(false), true),
        (Names::Full, Some(false), false),
        (Names::Short, Some(false), true),
        (Names::Short, Some(false), false),
        (Names::Digits, Some(true), true),
        (Names::Digits, Some(false), true),
        (Names::Digits, Some(false), false),
        (Names::Digits, None, false),
    ];
    let width_of = |spans: &[Span]| spans.iter().map(Span::width).sum::<usize>();
    for (names, keys, with_state) in forms {
        let (mut spans, pills) = views(names);
        let (right, right_pills) = status(keys, with_state);
        let used = width_of(&spans);
        let right_w = width_of(&right);
        if used + right_w <= width {
            spans.push(Span::raw(" ".repeat(width - used - right_w)));
            spans.extend(right);
            let x0 = area.x + (width - right_w) as u16;
            let buttons = keycap::place(right_pills, x0, area.y, area.right());
            return (Paragraph::new(Line::from(spans)), pills, buttons);
        }
    }
    let (spans, pills) = views(Names::Digits);
    (Paragraph::new(Line::from(spans)), pills, Vec::new())
}

#[cfg(test)]
mod tests;

/// The current view's hints as the footer draws them: each key on its
/// keycap plate with its word beside it, and the hints a click can press
/// (one action, never quit) as pills, offsets from the line's start.
fn hint_spans(app: &App) -> (Vec<Span<'static>>, keycap::Pills) {
    let cap = keycap::cap_style(&app.theme);
    let word = app.theme.subtle();
    let mut spans = Vec::new();
    let mut pills = keycap::Pills::new();
    // A key this frame already drew in a title, beside the choice it
    // cycles, is not repeated here: the footer keeps what no title shows.
    // The footer draws after the view, so `hits` holds every title's keys.
    let shown: Vec<Action> = app
        .hits
        .buttons
        .iter()
        .filter_map(|(_, b)| b.action())
        .collect();
    const SETUP_HINTS: &[Hint] = &[
        Hint::act(&[Action::Quit], "quit"),
        Hint::fixed("tab/0-9", "view"),
        Hint::act(&[Action::Settings], "settings"),
        Hint::act(&[Action::Help], "help"),
    ];
    let view = VIEWS[app.view_idx];
    let hints = if !app.alphai_enabled && view.requires_alphai() {
        SETUP_HINTS
    } else {
        view.hints_for(app)
    };
    let hints = hints.iter().filter(|h| {
        if !app.alphai_enabled
            && view.id() == ViewId::Split
            && h.actions.contains(&Action::CycleScope)
        {
            return false;
        }
        // Keep help and settings labelled even when the header shows
        // bare keys. Keep Brief in both places so it is easy to find
        // among Summary's layout and order controls.
        h.actions.is_empty()
            || h.actions.contains(&Action::Help)
            || h.actions.contains(&Action::Settings)
            || h.actions.contains(&Action::Brief)
            || !h.actions.iter().all(|a| shown.contains(a))
    });
    for (i, h) in hints.enumerate() {
        let keys = if h.actions.is_empty() {
            h.fixed.to_string()
        } else {
            keycap::label(&app.keymap.labels(h.actions))
        };
        if i > 0 {
            spans.push(Span::styled(" ", word));
        }
        let at = spans.iter().map(Span::width).sum::<usize>() as u16;
        spans.push(Span::styled(format!(" {keys} "), cap));
        spans.push(Span::styled(format!(" {}", h.label), word));
        if let [action] = h.actions
            && *action != Action::Quit
        {
            let width = spans.iter().map(Span::width).sum::<usize>() as u16 - at;
            pills.push((at, width, hits::Button::Key(*action)));
        }
    }
    (spans, pills)
}

/// The current view's hints with their live keys, as plain text. Split
/// out of `render_footer` so a test can measure it: the whole line has to
/// fit the 110-column terminal the README promises.
#[cfg(test)]
fn hints_text(app: &App) -> String {
    hint_spans(app)
        .0
        .iter()
        .map(|s| s.content.as_ref())
        .collect()
}

/// The keys of the overlay on top, while one is open. Help fits its own
/// controls to its box, including in bare mode.
fn overlay_hints(app: &App) -> Option<(hits::Modal, Vec<marked::Hint<'static>>)> {
    use hits::{Modal, Press};
    let text = |words| ("", words, None);
    let plain = |key, word| (key, word, None);
    let enter = |word| ("enter", word, Some(Press::ENTER));
    let key = |key, word, c| (key, word, Some(Press::key(KeyCode::Char(c))));
    let open = |word| ("⏎", word, Some(Press::Action(Action::Open)));
    let clear = ("ctrl-u", "clear", Some(Press::CLEAR));
    let cancel = ("esc", "cancel", Some(Press::ESC));
    let reading = |word| {
        vec![
            plain("↑↓/jk", "scroll"),
            plain("pgup/pgdn", "page"),
            open(word),
            ("esc/v", "close", Some(Press::ESC)),
        ]
    };
    Some(if app.prompt.open {
        let hints = match app.prompt.kind {
            PromptKind::AlphaiKey => vec![enter("save key"), clear, cancel],
            PromptKind::Ticker => vec![text("type a ticker"), enter("add"), cancel],
            PromptKind::Alert => vec![
                text(">= 150 / <= 140"),
                enter("arm"),
                text("empty clears"),
                cancel,
            ],
            PromptKind::Position => vec![
                text("qty and average price"),
                enter("save"),
                text("empty clears"),
                cancel,
            ],
        };
        (Modal::Prompt, hints)
    } else if app.ticker_search.open {
        let hints = vec![
            text("type to find"),
            plain("↑↓", "move"),
            enter("select"),
            cancel,
        ];
        (Modal::TickerSearch, hints)
    } else if app.settings.open {
        // The settings form is a text input; its keys are not remappable.
        let hints = settings::keys_help(app.settings.editing).to_vec();
        (Modal::Settings, hints)
    } else if app.article_overlay.open {
        (Modal::Article, reading("open in browser"))
    } else if app.calendar_overlay.is_some() {
        (Modal::Calendar, reading("open event"))
    } else if app.category_picker.open {
        let hints = vec![
            plain("↑↓", "move"),
            key("space", "toggle", ' '),
            key("o", "only this", 'o'),
            key("a", "all", 'a'),
            enter("apply"),
            cancel,
        ];
        (Modal::Categories, hints)
    } else {
        return None;
    })
}

/// Draws the footer and records what a click on it presses.
fn render_footer(f: &mut Frame, area: Rect, app: &mut App) {
    let mut pills = keycap::Pills::new();
    let mut named = None;
    let mut spans = if let Some((modal, hints)) = overlay_hints(app) {
        let line = marked::hint_line(&hints, keycap::cap_style(&app.theme), &app.theme);
        let spans = line.line.spans.clone();
        named = Some((modal, line));
        spans
    } else if app.help.open {
        Vec::new()
    } else {
        let (spans, hint_pills) = hint_spans(app);
        pills = hint_pills;
        spans
    };
    // What the app did on its own outranks what a source is complaining
    // about: after a fallback the errors are gone anyway, and the notice is
    // the only place the swap is explained. It goes in front of the hints
    // for its minute, since behind them it started past column 95 and a
    // common terminal cut it off.
    let mut shift = 0;
    if let Some(notice) = app.notice() {
        let notice = Span::styled(
            ellipsize(&format!(" {notice} "), 120),
            Style::new().fg(app.theme.warn).add_modifier(Modifier::BOLD),
        );
        shift = notice.width() as u16;
        spans.insert(0, notice);
    } else if let Some((symbol, error)) = app.errors.iter().next() {
        let msg = ellipsize(&format!("  {symbol}: {error}"), 120);
        spans.push(Span::styled(
            msg,
            Style::new()
                .fg(app.theme.error)
                .add_modifier(Modifier::BOLD),
        ));
    }
    let x = area.x + shift;
    app.hits
        .buttons
        .extend(keycap::place(pills, x, area.y, area.right()));
    if let Some((modal, line)) = named {
        line.record_on(Some(modal), &mut app.hits, x, area.y, area);
    }
    f.render_widget(Line::from(spans), area);
}
