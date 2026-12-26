//! Radar view: which tickers get more news than they usually do.
//!
//! One reading answers the whole list, so moving the cursor costs nothing.
//! `f` picks the whole market or the watchlist, `t` the last 24 or 4 hours.
//! The list carries each ticker's story count beside its usual one, how
//! unusual that is, the tone and the lead story; the pane under it has the
//! row's stories, SEC filings and insider buying.
//!
//! It describes coverage and nothing else: no wording here may read as
//! advice, and the activity gauge never takes the colors of a price move.
//! The cells are shared with the Split overview, which draws the same
//! reading for the watchlist.

use chrono::{DateTime, Utc};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Paragraph, Row, Table};

use crate::alphai::radar::{Cluster, ELEVATED, Filing, Reading, Snapshot, TONE_LEAN};
use crate::alphai::{self, RadarScope, RadarWindow};
use crate::app::{App, web_page};
use crate::keymap::Action;
use crate::theme::Theme;
use crate::ui::chart::move_color;
use crate::ui::hits::{Button, Hits, ListKind, Press};
use crate::ui::keycap::{self, Pills, Title};
use crate::ui::marked::{Marked, record_lines};
use crate::ui::{Hint, View, ViewId, ellipsize, news, time_axis};

/// Cells of the activity gauge: four up to the elevated line, two past it.
pub(crate) const PACE_W: u16 = 6;
const PACE_TO_LINE: f64 = 4.0;
/// "120 / 95.5" is as wide as a story count and its usual get.
pub(crate) const COUNT_W: u16 = 10;
/// "▲ 0.42".
pub(crate) const TONE_W: u16 = 6;
pub(crate) const AGE_W: u16 = 4;

const W_TICKER: u16 = 11;
const W_CHANGE: u16 = 8;
const GAP: u16 = 1;
const MARKER: u16 = 2;
const COMPANY_MIN: u16 = 14;
const COMPANY_MAX: u16 = 26;
const LEAD_MIN: u16 = 26;

/// Rows of the pane under the list, frame included: three filings and two
/// groups of insiders are its longest column. A short screen keeps the
/// stories alone and gives the rest to the list. The height never follows
/// the row, or the list would jump under the cursor.
const DETAIL_H: u16 = 10;
const DETAIL_SHORT_H: u16 = 8;
const SHORT: u16 = 26;
const LIST_MIN_H: u16 = 8;
/// From this width the pane puts the filings beside the stories.
const TWO_COLUMNS: u16 = 100;

pub struct RadarView;

impl View for RadarView {
    fn id(&self) -> ViewId {
        ViewId::Radar
    }

    fn title(&self) -> &'static str {
        "Radar"
    }

    fn hints(&self) -> &'static [Hint] {
        const HINTS: &[Hint] = &[
            Hint::act(&[Action::Quit], "quit"),
            Hint::fixed("tab/0-9", "view"),
            Hint::act(&[Action::Up, Action::Down], "row"),
            Hint::act(&[Action::Open], "its news"),
            Hint::act(&[Action::AddTicker], "add"),
            Hint::act(&[Action::CycleScope], "scope"),
            Hint::act(&[Action::NextPreset], "window"),
            Hint::act(&[Action::Refresh], "refresh"),
            Hint::act(&[Action::Help], "help"),
        ];
        HINTS
    }

    fn shows_radar(&self) -> bool {
        true
    }

    fn render(&self, f: &mut Frame, area: Rect, app: &mut App) {
        render_radar(f, area, app, app.now());
    }
}

pub(crate) fn render_radar(f: &mut Frame, area: Rect, app: &mut App, now: DateTime<Utc>) {
    let key = alphai::radar_key(app.radar_scope, app.radar_window);
    let rows = app.radar_slot().map(|slot| slot.data.results.len());
    let (list_area, detail_area) = match rows {
        Some(n) if n > 0 && area.height >= LIST_MIN_H + DETAIL_SHORT_H => {
            let detail = if area.height < SHORT {
                DETAIL_SHORT_H
            } else {
                DETAIL_H
            };
            let [list, detail] =
                Layout::vertical([Constraint::Min(0), Constraint::Length(detail)]).areas(area);
            (list, Some(detail))
        }
        _ => (area, None),
    };

    let (mut block, buttons) = panel(app, list_area);
    app.hits.buttons.extend(buttons);
    // A failed refresh keeps the last reading on screen and says so on the
    // border; only a cold failure takes the body.
    if news::render_gate_with(
        f,
        list_area,
        &block,
        app,
        if rows.is_some() { "" } else { &key },
        rows.is_none() && !nothing_to_ask(app),
    ) {
        return;
    }
    if nothing_to_ask(app) {
        let msg = "the watched tickers have prices only, no news under these symbols";
        f.render_widget(
            Paragraph::new(Line::from(msg).style(app.theme.subtle())).block(block),
            list_area,
        );
        return;
    }
    let Some(slot) = app.radar_slot() else {
        return;
    };
    let theme = app.theme;
    let mut below = Marked::from(status(app, &key, list_area.width, now));
    below.mark_name(&retries(app), Press::Action(Action::Refresh));
    block = block.title_bottom(below.line.clone().right_aligned());
    if slot.data.results.is_empty() {
        let hours = app.radar_window.name();
        let msg = match app.radar_scope {
            RadarScope::Market => format!("no ticker had news in the last {hours}"),
            RadarScope::Watchlist => {
                format!("no news found for the watched tickers in the last {hours}")
            }
        };
        f.render_widget(
            Paragraph::new(Line::from(msg).style(theme.subtle())).block(block),
            list_area,
        );
        return;
    }
    if app.radar_scope == RadarScope::Watchlist {
        let quiet: Vec<&str> = slot
            .tickers
            .iter()
            .filter(|t| app.symbols.contains(t) && slot.data.reading(t).is_none())
            .map(String::as_str)
            .collect();
        if !quiet.is_empty() {
            let text = format!(" no news found: {} ", quiet.join(" "));
            let room = usize::from(list_area.width / 2);
            block = block
                .title_bottom(Line::from(ellipsize(&text, room.max(12))).style(theme.subtle()));
        }
    }

    let cols = Columns::fit(
        list_area.width.saturating_sub(2 + MARKER),
        app.radar_scope == RadarScope::Watchlist,
    );
    let data = &slot.data;
    let table_rows: Vec<Row> = data
        .results
        .iter()
        .map(|r| list_row(app, r, &cols, now))
        .collect();
    let mut header = vec![Cell::from("Ticker")];
    let mut widths = vec![Constraint::Length(W_TICKER)];
    let mut push = |width: u16, title: Line<'static>| {
        if width > 0 {
            widths.push(Constraint::Length(width));
            header.push(Cell::from(title));
        }
    };
    push(cols.change, Line::from("Δ%").right_aligned());
    push(cols.company, Line::from("Company"));
    push(COUNT_W, Line::from("News/usual").right_aligned());
    push(PACE_W, Line::from("Pace"));
    push(TONE_W, Line::from("Tone"));
    push(cols.lead, Line::from("Lead story"));
    push(cols.age, Line::from("Age").right_aligned());

    let rows_area = Hits::rows_area(block.inner(list_area), 1);
    let selected = app.radar_row();
    let table = Table::new(table_rows, widths)
        .header(Row::new(header).style(Style::new().bold().underlined()))
        .block(block)
        .row_highlight_style(theme.selected())
        .highlight_symbol("▶ ");
    app.radar_state.select(selected);
    f.render_stateful_widget(table, list_area, &mut app.radar_state);
    app.hits
        .list(rows_area, app.radar_state.offset(), ListKind::Radar);
    let bottom = list_area.bottom().saturating_sub(1);
    below.record_right(&mut app.hits, list_area, bottom);

    if let Some(area) = detail_area
        && let Some(reading) = app.radar_reading()
    {
        let (block, buttons) = detail_panel(app, area, reading);
        let inner = block.inner(area);
        f.render_widget(block, area);
        let context = app
            .radar_slot()
            .is_some_and(|slot| slot.data.event_context.available());
        let columns = render_detail(f, inner, app, reading, context, now);
        app.hits.buttons.extend(buttons);
        for (area, lines) in columns {
            record_lines(&mut app.hits, &lines, area, 0);
        }
    }
}

/// A watchlist of provider spellings alone (`BINANCE:BTCUSDT`): there is no
/// request to make, and nothing that would ever load.
fn nothing_to_ask(app: &App) -> bool {
    app.alphai_enabled
        && app.radar_scope == RadarScope::Watchlist
        && alphai::radar::askable(&app.symbols).is_empty()
}

/// The list's frame: the scope and the window as pills behind their keys.
fn panel(app: &App, area: Rect) -> (ratatui::widgets::Block<'static>, Vec<(Rect, Button)>) {
    let theme = &app.theme;
    let title = |all: bool| -> Title {
        let mut spans = vec![Span::styled(
            " Radar ",
            Style::new().fg(theme.accent).add_modifier(Modifier::BOLD),
        )];
        let mut pills = Pills::new();
        spans.push(Span::raw(" "));
        push_switch(
            app,
            &mut spans,
            &mut pills,
            Action::CycleScope,
            RadarScope::ALL
                .iter()
                .filter(|s| all || **s == app.radar_scope)
                .map(|s| {
                    let button = if all {
                        Button::RadarScope(*s)
                    } else {
                        Button::Key(Action::CycleScope)
                    };
                    (s.name().to_string(), button, *s == app.radar_scope)
                })
                .collect(),
        );
        spans.push(Span::raw(" "));
        push_switch(
            app,
            &mut spans,
            &mut pills,
            Action::NextPreset,
            RadarWindow::ALL
                .iter()
                .map(|w| {
                    (
                        w.name().to_string(),
                        Button::RadarWindow(*w),
                        *w == app.radar_window,
                    )
                })
                .collect(),
        );
        (Line::from(spans), pills)
    };
    let corner = || {
        app.radar_slot().map(|slot| -> Title {
            let s = &slot.data.summary;
            let text = match app.radar_scope {
                RadarScope::Market => format!(
                    " {} tickers with news · {} elevated ",
                    s.active_tickers, s.elevated_tickers
                ),
                RadarScope::Watchlist => {
                    let elevated = slot.data.results.iter().filter(|r| r.elevated()).count();
                    format!(
                        " {} of {} with news · {elevated} elevated ",
                        slot.data.results.len(),
                        slot.tickers.len(),
                    )
                }
            };
            (Line::from(text).style(theme.subtle()), Pills::new())
        })
    };
    let forms = [
        (title(true), corner()),
        (title(true), None),
        (title(false), None),
    ];
    let (left, right) = keycap::fit(area.width, forms).unwrap_or_else(|| (title(false), None));
    keycap::panel(theme, area, left, right, true)
}

fn push_switch(
    app: &App,
    spans: &mut Vec<Span<'static>>,
    pills: &mut Pills,
    action: Action,
    choices: Vec<(String, Button, bool)>,
) {
    let key = app.keymap.labels(&[action]);
    if !key.is_empty() {
        keycap::push_keycap(spans, pills, &key, Some(Button::Key(action)), &app.theme);
    }
    keycap::push_choices(spans, pills, choices, &app.theme);
}

/// Which columns the list has room for: the company goes first, then the
/// age; the counts, the tone and the lead story stay.
struct Columns {
    change: u16,
    company: u16,
    lead: u16,
    age: u16,
}

impl Columns {
    fn fit(avail: u16, watched: bool) -> Self {
        let change = if watched { W_CHANGE } else { 0 };
        let with = |w: u16| if w > 0 { w + GAP } else { 0 };
        let fixed = W_TICKER + with(COUNT_W) + with(PACE_W) + with(TONE_W) + with(change) + GAP;
        let left = avail.saturating_sub(fixed);
        for (company, age) in [(COMPANY_MIN, AGE_W), (0, AGE_W)] {
            let taken = with(company) + with(age);
            if left >= taken + LEAD_MIN {
                // The lead story gets the first of the slack, the company
                // what is left up to its cap.
                let slack = left - taken - LEAD_MIN;
                let company = if company > 0 {
                    (company + slack / 3).min(COMPANY_MAX)
                } else {
                    0
                };
                return Self {
                    change,
                    company,
                    lead: left - with(company) - with(age),
                    age,
                };
            }
        }
        Self {
            change,
            company: 0,
            lead: left,
            age: 0,
        }
    }
}

fn list_row(app: &App, r: &Reading, cols: &Columns, now: DateTime<Utc>) -> Row<'static> {
    let theme = &app.theme;
    let watched = app.symbols.contains(&r.ticker);
    let mut ticker = vec![Span::styled(r.ticker.clone(), Style::new().bold())];
    // In the market list the watched names are the ones to find: marked by
    // a glyph as well as the accent.
    if watched && app.radar_scope == RadarScope::Market {
        ticker[0].style = ticker[0].style.fg(theme.accent);
        ticker.push(Span::styled(" •", Style::new().fg(theme.accent)));
    }
    let mut cells = vec![Cell::from(Line::from(ticker))];
    if cols.change > 0 {
        let quote = app.data.get(&r.ticker).map(|d| &d.quote);
        cells.push(match quote.and_then(|q| q.change_pct()) {
            Some(pct) => Cell::from(Line::from(format!("{pct:+.2}%")).right_aligned())
                .style(Style::new().fg(move_color(quote.and_then(|q| q.change()), theme))),
            None => Cell::from(""),
        });
    }
    if cols.company > 0 {
        cells.push(
            Cell::from(ellipsize(&company(r), usize::from(cols.company))).style(theme.subtle()),
        );
    }
    cells.push(Cell::from(count_line(r, theme)));
    cells.push(Cell::from(pace_line(r.news_z, theme)));
    cells.push(Cell::from(tone_line(r.sent.value, theme)));
    if cols.lead > 0 {
        let mut spans = Vec::new();
        for note in context_notes(r, now) {
            spans.push(Span::styled(
                format!("{note} · "),
                Style::new().fg(theme.accent),
            ));
        }
        push_lead(&mut spans, r, usize::from(cols.lead), theme);
        cells.push(Cell::from(Line::from(spans)));
    }
    if cols.age > 0 {
        cells.push(Cell::from(Line::from(lead_age(r, now)).right_aligned()).style(theme.subtle()));
    }
    Row::new(cells)
}

// -- cells shared with the Split overview --------------------------------------

/// The company as people write it: SEC names come in capitals with the
/// state of incorporation behind a slash ("COSTCO WHOLESALE CORP /NEW").
fn company(r: &Reading) -> String {
    let name = r.name.as_deref().unwrap_or_default();
    let name = name.split('/').next().unwrap_or(name).trim();
    if name.chars().any(char::is_lowercase) {
        return name.to_string();
    }
    name.split_whitespace()
        .map(|word| {
            // Initials stay as they are: IBM, KB, and a name that is its
            // own ticker (ASML).
            const WORDS: [&str; 9] = ["INC", "CO", "THE", "AND", "OF", "NEW", "LTD", "COM", "PLC"];
            if word == r.ticker || (word.len() <= 3 && !WORDS.contains(&word)) {
                return word.to_string();
            }
            let mut chars = word.chars();
            chars.next().map_or(String::new(), |first| {
                first.to_string() + &chars.as_str().to_lowercase()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// How many stories a window usually has, in as few digits as say it.
pub(crate) fn usual(expected: f64) -> String {
    if expected >= 9.95 {
        format!("{expected:.0}")
    } else if expected > 0.0 && expected < 0.05 {
        // 0.0 would read as "never", and it is only rare.
        "<0.1".into()
    } else {
        format!("{expected:.1}")
    }
}

/// Stories in the window against the usual count: "12 / 5.8". The usual
/// one is a dash while the ticker is too new to have one.
pub(crate) fn count_line(r: &Reading, theme: &Theme) -> Line<'static> {
    let count = Style::new().fg(theme.text);
    let count = if r.elevated() {
        Style::new().fg(theme.score_high).bold()
    } else {
        count
    };
    let expected = r.stories_expected.map_or("-".to_string(), usual);
    Line::from(vec![
        Span::styled(r.model_stories.to_string(), count),
        Span::styled(format!(" / {expected}"), theme.subtle()),
    ])
    .right_aligned()
}

/// How unusual the count is, as a gauge: a heavy line that reaches the
/// fourth cell at the elevated mark and turns to the attention color past
/// it. Never green or red, which here mean price and tone. Blank while the
/// ticker is too new to tell.
pub(crate) fn pace_line(z: Option<f64>, theme: &Theme) -> Line<'static> {
    let Some(z) = z else {
        return Line::from("");
    };
    let width = usize::from(PACE_W);
    let halves = ((z.max(0.0) / ELEVATED * PACE_TO_LINE * 2.0).round() as usize).min(width * 2);
    let mut heavy = "━".repeat(halves / 2);
    if halves % 2 == 1 {
        heavy.push('╸');
    }
    let used = halves.div_ceil(2);
    let style = if z >= ELEVATED {
        Style::new().fg(theme.score_high).bold()
    } else {
        Style::new().fg(theme.text)
    };
    Line::from(vec![
        Span::styled(heavy, style),
        Span::styled("─".repeat(width - used), theme.faint()),
    ])
}

/// The tone of the stories: the arrow the feeds use for sentiment, and how
/// far it leans. A dash while too few stories carry one.
pub(crate) fn tone_line(value: Option<f64>, theme: &Theme) -> Line<'static> {
    let Some(value) = value else {
        return Line::styled("-", theme.faint());
    };
    let (glyph, style) = tone_mark(value, theme);
    Line::from(vec![
        Span::styled(glyph, style),
        Span::styled(format!(" {:.2}", value.abs()), style),
    ])
}

fn tone_mark(value: f64, theme: &Theme) -> (&'static str, Style) {
    if value > TONE_LEAN {
        ("▲", Style::new().fg(theme.pos))
    } else if value < -TONE_LEAN {
        ("▼", Style::new().fg(theme.neg))
    } else {
        ("·", theme.subtle())
    }
}

fn tone_word(value: f64) -> &'static str {
    if value > TONE_LEAN {
        "positive"
    } else if value < -TONE_LEAN {
        "negative"
    } else {
        "mixed"
    }
}

/// The lead story in what is left of `width` after the spans already there.
/// Quiet when every story in the window is about the market at large.
pub(crate) fn push_lead(spans: &mut Vec<Span<'static>>, r: &Reading, width: usize, theme: &Theme) {
    let used: usize = spans.iter().map(Span::width).sum();
    let Some(lead) = r.lead().filter(|_| width > used) else {
        return;
    };
    let style = if r.model_stories == 0 {
        theme.subtle()
    } else {
        Style::new().fg(theme.text)
    };
    spans.push(Span::styled(ellipsize(&lead.title, width - used), style));
}

pub(crate) fn lead_age(r: &Reading, now: DateTime<Utc>) -> String {
    r.lead()
        .and_then(|e| e.time_published)
        .map_or(String::new(), |at| age(at, now))
}

/// "35m", "4h", "3d", the way the feeds write an age.
pub(crate) fn age(at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    match (now - at).num_minutes().max(0) {
        mins @ 0..=59 => format!("{mins}m"),
        mins @ 60..=1439 => format!("{}h", mins / 60),
        mins => format!("{}d", mins / 1440),
    }
}

/// What the SEC side of the reading adds to a row: a filing of the last
/// day, and several insiders buying within the last week. Older ones are in
/// the pane, they are not news any more.
pub(crate) fn context_notes(r: &Reading, now: DateTime<Utc>) -> Vec<String> {
    let mut notes = Vec::new();
    if let Some((form, at)) = r
        .event_context
        .filings
        .iter()
        .filter_map(|f| Some((f.form.as_str(), f.filed_at?)))
        .filter(|(_, at)| now - *at < chrono::Duration::hours(24))
        .max_by_key(|(_, at)| *at)
    {
        notes.push(format!("{form} {}", age(at, now)));
    }
    if let Some(cluster) = r
        .event_context
        .cluster_buys
        .iter()
        .filter(|c| c.buyers > 1)
        .find(|c| {
            c.known_at
                .is_some_and(|at| now - at < chrono::Duration::days(7))
        })
    {
        notes.push(format!("{} insiders bought", cluster.buyers));
    }
    notes
}

/// "r retries", or nothing with no key for it.
fn retries(app: &App) -> String {
    keycap::key_word(app, Action::Refresh).map_or(String::new(), |key| format!("{key} retries"))
}

/// When the reading ends and how late the plan gets it, or what went wrong
/// with the last request. The delay is never left out: a count an hour old
/// must not pass for a live one.
pub(crate) fn status(app: &App, key: &str, width: u16, now: DateTime<Utc>) -> Line<'static> {
    let theme = &app.theme;
    if let Some(error) = app.alphai_errors.get(key) {
        let retry = match retries(app) {
            keys if keys.is_empty() => keys,
            keys => format!(" · {keys}"),
        };
        // The rows of the last reading stay, and so does their time.
        let kept = app.radar.get(key).map_or(String::new(), |slot| {
            format!(" {} ·", as_of(app, &slot.data, now))
        });
        let room = usize::from(width).saturating_sub(kept.chars().count() + 3);
        return Line::from(vec![
            Span::styled(kept, theme.subtle()),
            Span::styled(
                format!(
                    " {} ",
                    ellipsize(&format!("radar: {error}{retry}"), room.max(12))
                ),
                Style::new().fg(theme.error),
            ),
        ]);
    }
    let Some(slot) = app.radar.get(key) else {
        return Line::from(if app.is_loading(key) {
            " radar loading… "
        } else {
            ""
        })
        .style(theme.subtle());
    };
    let mut text = as_of(app, &slot.data, now);
    if text.chars().count() + 4 > usize::from(width) {
        // A narrow panel drops words, never the delay.
        text = text
            .replacen("news as of ", "", 1)
            .replacen(" on this plan", "", 1);
    }
    Line::from(format!(" {text} ")).style(theme.subtle())
}

fn as_of(app: &App, data: &Snapshot, now: DateTime<Utc>) -> String {
    let mut out = String::from("news");
    if let Some(at) = data.as_of {
        let ts = at.timestamp();
        // The date only when it is not today's: a laptop opened on Monday.
        let fmt = if now - at > chrono::Duration::hours(18) {
            "%d %b %H:%M"
        } else {
            "%H:%M"
        };
        out.push_str(&format!(
            " as of {} {}",
            time_axis::label(ts, fmt, app.chart.timezone, true),
            time_axis::zone_name(app.chart.timezone, true),
        ));
    }
    match data.access.delay_seconds / 60 {
        0 => {}
        minutes => out.push_str(&format!(" · {minutes} min delay on this plan")),
    }
    out
}

// -- the pane under the list ---------------------------------------------------

fn detail_panel(
    app: &App,
    area: Rect,
    r: &Reading,
) -> (ratatui::widgets::Block<'static>, Vec<(Rect, Button)>) {
    let watched = app.symbols.contains(&r.ticker);
    let items: &[(Action, &str, bool)] = if watched {
        &[(Action::Open, "its news", true)]
    } else {
        &[
            (Action::Open, "its news", true),
            (Action::AddTicker, "watch", true),
        ]
    };
    let name = company(r);
    let heading = if name.is_empty() {
        format!(" {} ", r.ticker)
    } else {
        format!(" {} · {name} ", r.ticker)
    };
    keycap::heading_with_actions(app, area, &heading, items, false)
}

fn render_detail(
    f: &mut Frame,
    area: Rect,
    app: &App,
    r: &Reading,
    context: bool,
    now: DateTime<Utc>,
) -> Vec<(Rect, Vec<Marked>)> {
    let mut draw = |lines: Vec<Marked>, area: Rect| {
        let text: Vec<Line> = lines.iter().map(|l| l.line.clone()).collect();
        f.render_widget(Paragraph::new(text), area);
        (area, lines)
    };
    if area.width < TWO_COLUMNS {
        let mut lines = story_lines(app, r, area.width, now);
        // One column: the SEC side takes the blank line over the stories,
        // and only when it has something to say.
        if context && let Some(line) = context_line(app, r, now) {
            lines[2] = line.into();
        }
        return vec![draw(lines, area)];
    }
    let [left, _, right] = Layout::horizontal([
        Constraint::Percentage(62),
        Constraint::Length(2),
        Constraint::Min(0),
    ])
    .areas(area);
    vec![
        draw(story_lines(app, r, left.width, now), left),
        draw(context_lines(app, r, right.width, context, now), right),
    ]
}

/// The filings and the insider buying in one line, or none.
fn context_line(app: &App, r: &Reading, now: DateTime<Utc>) -> Option<Line<'static>> {
    let mut parts: Vec<String> = r
        .event_context
        .filings
        .iter()
        .take(2)
        .map(|f| filing_head(app, f))
        .collect();
    parts.extend(
        r.event_context
            .cluster_buys
            .iter()
            .take(1)
            .map(|c| cluster_text(c, now)),
    );
    (!parts.is_empty()).then(|| Line::styled(parts.join(" · "), Style::new().fg(app.theme.accent)))
}

/// "23 Dec 8-K".
fn filing_head(app: &App, filing: &Filing) -> String {
    let day = filing.filed_at.map_or(String::new(), |at| {
        time_axis::label(at.timestamp(), "%d %b ", app.chart.timezone, true)
    });
    format!("{day}{}", filing.form)
}

fn cluster_text(cluster: &Cluster, now: DateTime<Utc>) -> String {
    let when = cluster
        .known_at
        .map_or(String::new(), |at| format!(", {} ago", age(at, now)));
    format!("{} insiders bought{when}", cluster.buyers)
}

/// The reading in words, then the stories behind it, each a link to where
/// Enter would take it in the News view and its outlet to the original.
fn story_lines(app: &App, r: &Reading, width: u16, now: DateTime<Utc>) -> Vec<Marked> {
    let theme = &app.theme;
    let width = usize::from(width);
    let window = app.radar_window.name();
    let subtle = theme.subtle();
    let text = Style::new().fg(theme.text);
    let plural = |n: u64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });

    let mut count = vec![Span::styled(
        format!(
            "{} in {window}",
            plural(r.model_stories, "story", "stories")
        ),
        text.bold(),
    )];
    match (r.stories_expected, r.news_z) {
        (Some(expected), Some(_)) => {
            count.push(Span::styled(format!(", usually {}", usual(expected)), text));
            let word = if r.elevated() {
                Some(("elevated", Style::new().fg(theme.score_high).bold()))
            } else if r.model_stories as f64 <= expected {
                Some(("no more than usual", subtle))
            } else {
                None
            };
            if let Some((word, style)) = word {
                count.push(Span::styled(" · ", theme.faint()));
                count.push(Span::styled(word, style));
            }
        }
        _ => count.push(Span::styled(", too little history to compare", subtle)),
    }
    count.push(Span::styled(" · ", theme.faint()));
    count.push(Span::styled(plural(r.outlets, "outlet", "outlets"), subtle));
    let broad = r.stories.saturating_sub(r.model_stories);
    if broad > 0 {
        count.push(Span::styled(" · ", theme.faint()));
        count.push(Span::styled(
            format!("{broad} more on the wider market"),
            subtle,
        ));
    }

    let tone = match r.sent.value {
        None => vec![Span::styled("tone: too few stories to say", subtle)],
        Some(value) => {
            let (glyph, style) = tone_mark(value, theme);
            let mut spans = vec![
                Span::styled("tone ", subtle),
                Span::styled(format!("{glyph} {} {value:+.2}", tone_word(value)), style),
            ];
            if let Some(delta) = r.sent_delta {
                spans.push(Span::styled(
                    format!(
                        ", {} {:.2} from the {window} before",
                        if delta < 0.0 { "down" } else { "up" },
                        delta.abs()
                    ),
                    subtle,
                ));
            }
            spans
        }
    };
    let mut lines = [Line::from(count), Line::from(tone), Line::from("")]
        .map(Marked::from)
        .to_vec();
    for story in &r.evidence {
        let when = story
            .time_published
            .map_or(String::new(), |at| age(at, now));
        let head = format!("{when:>3}  ");
        let source = format!("  {}", story.source_domain);
        let mut room = width.saturating_sub(head.len());
        // The outlet where the title leaves it room, the title first.
        let with_source = !story.source_domain.is_empty()
            && room >= Span::raw(&story.title).width() + source.len();
        if with_source {
            room -= source.len();
        }
        let pages = app.story_pages(story);
        let mut line = Marked::default();
        line.push(head, subtle);
        let title = ellipsize(&story.title, room.max(1));
        line.push_page(title, text, pages.enter, theme);
        if with_source {
            line.push("  ", subtle);
            line.push_page(&story.source_domain, theme.faint(), pages.original, theme);
        }
        lines.push(line);
    }
    lines
}

/// The company's own filings and what its insiders bought. Where the API
/// has no such side for the ticker the pane says so: a blank would read as
/// "none".
fn context_lines(
    app: &App,
    r: &Reading,
    width: u16,
    available: bool,
    now: DateTime<Utc>,
) -> Vec<Marked> {
    let theme = &app.theme;
    let width = usize::from(width);
    let subtle = theme.subtle();
    let text = Style::new().fg(theme.text);
    let heading = |words: &str| Marked::from(Line::styled(words.to_string(), text.bold()));
    let context = &r.event_context;
    if !available {
        return vec![Line::styled("SEC filings could not be read", subtle).into()];
    }
    let (Some(filings), Some(clusters)) = (context.filings_count, context.cluster_buys_count)
    else {
        let text = match context.reason.as_deref() {
            Some("non_sec_symbol") => "Not an SEC filer",
            _ => "SEC filings are not known for this ticker",
        };
        return vec![Line::styled(text, subtle).into()];
    };
    let mut lines = vec![heading("8-K and 6-K filings, 7 days")];
    if filings == 0 {
        lines.push(Line::styled("none", subtle).into());
    }
    for filing in context.filings.iter().take(3) {
        let head = filing_head(app, filing);
        let title = filing.news_title.as_deref().unwrap_or_default();
        let room = width.saturating_sub(head.len() + 2);
        // The filing itself, by its form or by its title where it has one.
        let page = filing.sec_url.as_deref().and_then(web_page);
        let mut line = Marked::default();
        if title.is_empty() {
            line.push_page(head, subtle, page, theme);
        } else {
            line.push(format!("{head}  "), subtle);
            line.push_page(ellipsize(title, room.max(1)), text, page, theme);
        }
        lines.push(line);
    }
    lines.push(Marked::default());
    lines.push(heading("Insiders buying together, 30 days"));
    if clusters == 0 {
        lines.push(Line::styled("none", subtle).into());
    }
    for cluster in context.cluster_buys.iter().take(2) {
        lines.push(Line::styled(cluster_text(cluster, now), text).into());
    }
    lines
}
