//! The Earnings view: AlphAI's structured read of the selected ticker's
//! latest earnings filing, and what is scheduled next.
//!
//! The whole body is one scrollable paragraph, built to the pane's width and
//! pre-wrapped here rather than by the widget: a metrics table wrapped by
//! `Paragraph` loses its columns, and a separate table widget would give the
//! view a second scroll axis. Nothing is dropped when the terminal is short,
//! the section order is the priority order and the rest scrolls.

use chrono::{DateTime, Local, NaiveDate, Utc};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

use crate::alphai::{
    self, CalendarEvent, EarningsRead, KeyMetric, TickerEarnings, short_metric, signed_change,
};
use crate::app::App;
use crate::keymap::Action;
use crate::theme::Theme;
use crate::ui::hits::{Button, Press, Scroll};
use crate::ui::keycap;
use crate::ui::marked::{self, Mark, Marked, SITE};
use crate::ui::{Hint, View, ViewId, ellipsize, news};

/// Room the verdict needs in the top border, right of the title.
const VERDICT_ROOM: u16 = 12;

/// Shortest pane that still gets the schedule strip; below this every row
/// belongs to the read itself.
const AHEAD_MIN_HEIGHT: u16 = 10;

/// Widest a line of prose grows, whatever the terminal allows. Long lines
/// are hard to track back to the next one; every typographic measure worth
/// the name lands near here.
const PROSE_MAX: usize = 96;

/// Narrowest metric name column worth printing. Columns are dropped to hold
/// it (see `metric_columns`).
const NAME_MIN: usize = 18;

/// Wider figures appear below their row, labelled with the column header.
const CELL_MAX: usize = 16;

/// Caps on the long lists, so a filing with fifty concerns cannot bury the
/// analysis. Counting rows here keeps the layout deterministic and testable,
/// unlike dropping sections by the height that happens to be free.
const LIST_CAP: usize = 5;
const SHORT_LIST_CAP: usize = 4;
const SEGMENT_CAP: usize = 6;
const QUOTE_CAP: usize = 2;
/// Older reads rendered in short form under the newest one.
const HISTORY_CAP: usize = 3;

pub struct EarningsView;

impl View for EarningsView {
    fn id(&self) -> ViewId {
        ViewId::Earnings
    }

    fn title(&self) -> &'static str {
        "Earnings"
    }

    fn short_title(&self) -> &'static str {
        "Earn"
    }

    fn hints(&self) -> &'static [Hint] {
        const HINTS: &[Hint] = &[
            Hint::act(&[Action::Quit], "quit"),
            Hint::fixed("1-9", "view"),
            Hint::act(&[Action::Up, Action::Down], "scroll"),
            Hint::act(&[Action::Left, Action::Right], "ticker"),
            Hint::act(&[Action::PriceAlert], "alert"),
            Hint::act(&[Action::PageUp, Action::PageDown], "page"),
            Hint::act(&[Action::Open], "open"),
            Hint::act(&[Action::Refresh], "refresh"),
            Hint::act(&[Action::Help], "help"),
        ];
        HINTS
    }

    fn shows_earnings(&self) -> bool {
        true
    }

    fn render(&self, f: &mut Frame, area: Rect, app: &mut App) {
        let symbol = app.earnings_symbol().to_string();
        let key = alphai::earnings_key(&symbol);
        let theme = app.theme;
        let missing = !app.earnings.contains_key(&symbol);
        let gate = theme.panel_titled(format!(" Earnings · {symbol} "));
        if news::render_gate_with(f, area, &gate, app, &key, missing) {
            return;
        }

        let data = &app.earnings[&symbol].data;
        let next = next_report(super::calendar::next_report_day(app, &symbol, app.now()));
        let latest = app.shown_earnings();
        let head = match latest {
            Some(read) => format!(" Earnings · {symbol} · {} ", period_of(read)),
            None => format!(" Earnings · {symbol} "),
        };
        let room = area.width.saturating_sub(VERDICT_ROOM) as usize;
        // With more than one ticker the name sits between the keys that
        // step through the watchlist, each a click away.
        let stepper = (app.symbols.len() > 1).then(|| {
            let mut spans = vec![Span::styled(
                " Earnings ",
                Style::new().fg(theme.accent).add_modifier(Modifier::BOLD),
            )];
            let mut pills = keycap::Pills::new();
            let (prev, next) = (
                app.keymap.labels(&[Action::Left]),
                app.keymap.labels(&[Action::Right]),
            );
            if !prev.is_empty() {
                let button = Some(Button::Key(Action::Left));
                keycap::push_keycap(&mut spans, &mut pills, &prev, button, &theme);
                spans.push(Span::raw(" "));
            }
            spans.push(Span::styled(
                symbol.clone(),
                Style::new().fg(theme.accent).add_modifier(Modifier::BOLD),
            ));
            if !next.is_empty() {
                spans.push(Span::raw(" "));
                let button = Some(Button::Key(Action::Right));
                keycap::push_cap(&mut spans, &mut pills, &next, button, &theme);
            }
            spans.push(Span::raw(" "));
            if let Some(read) = latest {
                spans.push(Span::styled(
                    format!("· {} ", period_of(read)),
                    Style::new().fg(theme.accent).add_modifier(Modifier::BOLD),
                ));
            }
            (Line::from(spans), pills)
        });
        let mut title_hits = Vec::new();
        let mut block = match stepper.filter(|(line, _)| line.width() <= room) {
            Some((line, pills)) => {
                title_hits = keycap::place_left(pills, area);
                theme.panel().title(line)
            }
            None => theme.panel_titled(ellipsize(&head, room)),
        };
        if let Some(word) = latest.map(|r| r.report().verdict.clone())
            && !word.is_empty()
        {
            block = block.title_top(Line::from(verdict_span(&word, &theme)).right_aligned());
        }
        // With a read on screen the date belongs in the frame; without one
        // the body already answers with it, and twice reads as a glitch.
        if let Some(next) = next.clone().filter(|_| latest.is_some()) {
            block = block.title_bottom(Line::styled(next, theme.subtle()).right_aligned());
        }
        // Where Enter goes, named on the frame so it stays while the read
        // scrolls.
        let mut site = Marked::default();
        if let Some(url) = latest.and_then(EarningsRead::alphai_url) {
            let used = next.as_deref().map_or(0, UnicodeWidthStr::width) + SITE.len() + 4;
            if used <= usize::from(area.width) {
                site.push(" ", theme.subtle());
                site.push_marked(SITE, marked::link_style(&theme), Mark::Page(url));
                site.push(" ", theme.subtle());
                block = block.title_bottom(site.line.clone());
            }
        }

        let inner = block.inner(area);
        let ahead = app
            .calendar
            .as_ref()
            .map(|slot| ahead_line(&slot.events, Utc::now()))
            .filter(|line| !line.is_empty());
        let strip_h = u16::from(ahead.is_some() && inner.height >= AHEAD_MIN_HEIGHT);
        f.render_widget(block, area);
        let banner = calendar_banner(app);
        let banner_h = u16::from(banner.is_some());
        let [banner_area, body, strip] = Layout::vertical([
            Constraint::Length(banner_h),
            Constraint::Min(1),
            Constraint::Length(strip_h),
        ])
        .areas(inner);
        let mut notes = Vec::new();
        if let Some(banner) = banner {
            let text = ellipsize(&banner, banner_area.width as usize);
            let mut line = Marked::from(Line::from(text).style(theme.subtle()));
            for key in ["r to retry", "r to open"] {
                line.mark_name(key, Press::Action(Action::Refresh));
            }
            f.render_widget(&line.line, banner_area);
            notes.push(line);
        }
        let lines = if app
            .earnings_target
            .as_ref()
            .is_some_and(|t| t.event.report_read.is_some())
            && latest.is_none()
        {
            let text = if app.is_loading(&key) {
                "Loading the selected calendar read…"
            } else {
                "Selected calendar read unavailable · r to retry"
            };
            let mut line = Marked::from(Line::from(text).style(theme.subtle()));
            line.mark_name("r to retry", Press::Action(Action::Refresh));
            vec![line]
        } else if app.earnings_target.is_some()
            && let Some(read) = latest
        {
            let also = release_also(app, read);
            read_lines(read, &symbol, body.width as usize, &theme, &also)
        } else {
            let also = data
                .latest()
                .map(|read| release_also(app, read))
                .unwrap_or_default();
            body_lines(
                data,
                &symbol,
                body.width as usize,
                &theme,
                next.as_deref(),
                &also,
            )
        };
        let max_scroll = lines.len().saturating_sub(body.height as usize);
        app.earnings_scroll = app.earnings_scroll.min(max_scroll as u16);
        let text: Vec<Line> = lines.iter().map(|l| l.line.clone()).collect();
        f.render_widget(Paragraph::new(text).scroll((app.earnings_scroll, 0)), body);
        app.hits.scrolls.push((body, Scroll::Earnings));
        marked::record_lines(&mut app.hits, &notes, banner_area, 0);
        marked::record_lines(&mut app.hits, &lines, body, app.earnings_scroll);
        site.record_title(&mut app.hits, area, area.bottom().saturating_sub(1));
        if let Some(text) = ahead {
            let room = strip.width.saturating_sub(6) as usize;
            f.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled("Ahead ", Style::new().fg(theme.accent)),
                    Span::styled(ellipsize(&text, room), theme.subtle()),
                ])),
                strip,
            );
        }
        app.hits.buttons.extend(title_hits);
    }
}

/// The verdict word, colored the way the site colors it. Only this one span
/// carries a judgement: the metric changes stay uncolored, because whether a
/// rise is good depends on the metric and the client cannot know.
pub(crate) fn verdict_span(verdict: &str, theme: &Theme) -> Span<'static> {
    let style = match verdict {
        "strong" | "solid" => Style::new().fg(theme.pos),
        "weak" => Style::new().fg(theme.neg),
        _ => theme.subtle(),
    };
    Span::styled(format!(" {verdict} "), style.add_modifier(Modifier::BOLD))
}

/// "next report Nov 17, 2026" for the bottom border, or None when the
/// no date is available. The calendar uses dates marked confirmed by the
/// source; the client does not infer dates from the filing cadence.
fn next_report(day: Option<NaiveDate>) -> Option<String> {
    let shown = day?.format("%b %-d, %Y").to_string();
    Some(format!(" next report {shown} "))
}

/// The body: the newest read in full, older ones in short form below it, or
/// the state that explains why there is no read.
fn body_lines(
    data: &TickerEarnings,
    symbol: &str,
    width: usize,
    theme: &Theme,
    next: Option<&str>,
    also: &[String],
) -> Vec<Marked> {
    if data.unknown {
        let lines = [
            Line::from(""),
            Line::from(format!("  AlphAI has no earnings coverage for {symbol}.")).bold(),
            Line::from(""),
            Line::from("  Reads are built from a company's own SEC filing, so they exist")
                .style(theme.subtle()),
            Line::from("  for listed companies only.").style(theme.subtle()),
        ];
        return lines.map(Marked::from).into();
    }
    let Some(read) = data.latest() else {
        let mut lines = vec![
            Line::from(""),
            Line::from(format!("  No earnings read for {symbol} yet.")).bold(),
            Line::from(""),
            Line::from("  A read is AlphAI's structured analysis of the company's own")
                .style(theme.subtle()),
            Line::from("  earnings filing, with every figure checked against the filing")
                .style(theme.subtle()),
            Line::from("  text. A read may not yet be available for a recent filing.")
                .style(theme.subtle()),
            Line::from(""),
        ];
        lines.push(match next {
            Some(next) => Line::from(format!("  {}", next.trim())).style(theme.subtle()),
            None => Line::from("  No next report date is available in the current calendar.")
                .style(theme.subtle()),
        });
        return lines.into_iter().map(Marked::from).collect();
    };

    let mut lines = read_lines(read, symbol, width, theme, also);
    let older = &data.reports[1..];
    for read in older.iter().take(HISTORY_CAP) {
        lines.push(Marked::default());
        lines.extend(short_read_lines(read, width, theme));
    }
    if older.len() > HISTORY_CAP {
        let more = format!("  +{} older reads", older.len() - HISTORY_CAP);
        lines.push(Marked::default());
        lines.push(Line::from(more).style(theme.subtle()).into());
    }
    lines
}

/// What else the read's filing announced (`event::release_lines`), found
/// by uid in whatever feed the cache holds: the ticker's news or its Events
/// scope. Costs no request, and is simply absent until one of them has
/// loaded the filing's row.
fn release_also(app: &App, read: &EarningsRead) -> Vec<String> {
    app.find_article_by_uid(&read.uid)
        .and_then(crate::event::shown)
        .map(crate::event::release_lines)
        .unwrap_or_default()
}

/// One read, in full; `also` lists what else its release announced. The
/// headline opens the read's page, like Enter.
fn read_lines(
    read: &EarningsRead,
    symbol: &str,
    width: usize,
    theme: &Theme,
    also: &[String],
) -> Vec<Marked> {
    let url = read.alphai_url();
    let headline = wrap(&read.report().headline, width, "  ", None);
    let mut lines = vec![meta_line(read, symbol, width, theme).into()];
    lines.extend(headline.into_iter().map(|row| match &url {
        Some(url) => {
            let text = row.to_string();
            let mut line = Marked::from(Line::from("  "));
            let page = Mark::Page(url.clone());
            line.push_marked(text.trim_start(), marked::link_style(theme), page);
            line
        }
        None => row.into(),
    }));
    let analysis = analysis_lines(read, width, theme, also);
    lines.extend(analysis.into_iter().map(Marked::from));
    lines
}

fn analysis_lines(
    read: &EarningsRead,
    width: usize,
    theme: &Theme,
    also: &[String],
) -> Vec<Line<'static>> {
    let r = read.report();
    let mut lines = Vec::new();
    if !r.verdict_reason.is_empty() {
        lines.push(Line::from(""));
        lines.extend(wrap(&r.verdict_reason, width, "  ", None));
    }

    lines.extend(metric_lines(&r.key_metrics, width, theme));

    if !r.segments.is_empty() {
        lines.push(Line::from(""));
        lines.push(section("Segments", theme));
        for s in r.segments.iter().take(SEGMENT_CAP) {
            let mut head = format!("  {} {}", s.name, short_metric(&s.revenue));
            for (change, label) in [(&s.qoq_change, "q/q"), (&s.yoy_change, "y/y")] {
                if let Some(c) = change.as_deref().filter(|c| !c.is_empty()) {
                    head.push_str(&format!(" · {} {label}", signed_change(c)));
                }
            }
            lines.push(Line::from(ellipsize(&head, width)));
            if !s.driver.is_empty() {
                lines.extend(wrap(&s.driver, width, "    ", Some(theme.subtle())));
            }
        }
    }

    if let Some(g) = &r.guidance {
        lines.push(Line::from(""));
        let head = if g.period.is_empty() {
            "Guidance".to_string()
        } else {
            format!("Guidance · {}", g.period)
        };
        lines.push(section(&head, theme));
        for (label, value) in [
            ("revenue", &g.revenue),
            ("gross margin", &g.gross_margin),
            ("operating expenses", &g.operating_expenses),
            ("tax rate", &g.tax_rate),
        ] {
            if let Some(v) = value.as_deref().filter(|v| !v.is_empty()) {
                lines.extend(wrap(v, width, &format!("  {label:<18}  "), None));
            }
        }
        for other in g.other.iter().take(SHORT_LIST_CAP) {
            lines.extend(wrap(other, width, "  ", None));
        }
    }

    if !also.is_empty() {
        lines.push(Line::from(""));
        lines.push(section("Also in this release", theme));
        for line in also {
            lines.extend(wrap(line, width, "  ", None));
        }
    }

    if !r.vs_prior_guidance.is_empty() {
        lines.push(Line::from(""));
        lines.push(section("Versus prior guidance", theme));
        for c in &r.vs_prior_guidance {
            lines.extend(wrap(
                &format!(
                    "{}: {} against {} ({})",
                    c.metric, c.actual, c.prior_guidance, c.verdict
                ),
                width,
                "  ",
                None,
            ));
        }
    }

    for (title, items, cap) in [
        ("Concerns", &r.concerns, LIST_CAP),
        ("What to watch", &r.what_to_watch, LIST_CAP),
        ("Drivers", &r.drivers, LIST_CAP),
        ("Capital returns", &r.capital_returns, SHORT_LIST_CAP),
        (
            "Balance sheet and cash flow",
            &r.balance_sheet_cash_flow,
            SHORT_LIST_CAP,
        ),
    ] {
        if items.is_empty() {
            continue;
        }
        lines.push(Line::from(""));
        lines.push(section(title, theme));
        for item in items.iter().take(cap) {
            lines.extend(wrap(item, width, "  · ", None));
        }
        if items.len() > cap {
            lines.push(Line::from(format!("  +{} more", items.len() - cap)).style(theme.subtle()));
        }
    }

    if !r.quotes.is_empty() {
        lines.push(Line::from(""));
        lines.push(section("Management, verbatim", theme));
        for q in r.quotes.iter().take(QUOTE_CAP) {
            let who = match q.role.as_deref().filter(|role| !role.is_empty()) {
                Some(role) => format!("{}, {role}", q.speaker),
                None => q.speaker.clone(),
            };
            lines.push(Line::from(ellipsize(&format!("  {who}"), width)).style(theme.subtle()));
            lines.extend(wrap(&q.text, width, "    ", None));
        }
    }

    if !r.narrative().is_empty() {
        lines.push(Line::from(""));
        lines.push(section("Analysis", theme));
        for para in r.narrative().split("\n\n") {
            if para.trim().is_empty() {
                continue;
            }
            lines.extend(wrap(para.trim(), width, "  ", None));
            lines.push(Line::from(""));
        }
        lines.pop();
    }

    if !r.missing_items.is_empty() {
        lines.push(Line::from(""));
        lines.push(section("Not in the filing", theme));
        for item in r.missing_items.iter().take(LIST_CAP) {
            lines.extend(wrap(item, width, "  · ", Some(theme.subtle())));
        }
        if r.missing_items.len() > LIST_CAP {
            lines.push(
                Line::from(format!("  +{} more", r.missing_items.len() - LIST_CAP))
                    .style(theme.subtle()),
            );
        }
    }
    lines
}

/// An older quarter: enough to compare against the one above it.
fn short_read_lines(read: &EarningsRead, width: usize, theme: &Theme) -> Vec<Marked> {
    let r = read.report();
    let filed = read
        .filed()
        .map(|t| t.with_timezone(&Local).format("%-d %b %Y").to_string())
        .unwrap_or_default();
    let mut head = Marked::from(Line::from(vec![
        Span::styled(
            format!(" {} ", period_of(read)),
            Style::new()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD | Modifier::REVERSED),
        ),
        Span::styled(format!(" {} {filed}", read.form()), theme.subtle()),
    ]));
    if let Some(url) = read.alphai_url() {
        head.push(" · ", theme.subtle());
        head.push_marked(SITE, marked::link_style(theme), Mark::Page(url));
    }
    let mut lines = Vec::new();
    if !r.verdict.is_empty() {
        lines.push(Line::from(vec![
            Span::from("  "),
            verdict_span(&r.verdict, theme),
        ]));
    }
    if !r.verdict_reason.is_empty() {
        lines.extend(wrap(&r.verdict_reason, width, "  ", Some(theme.subtle())));
    }
    let metrics: Vec<KeyMetric> = r.key_metrics.iter().take(LIST_CAP).cloned().collect();
    lines.extend(metric_lines(&metrics, width, theme));
    let rest = lines.into_iter().map(Marked::from);
    std::iter::once(head).chain(rest).collect()
}

/// The period the read covers: the read row states it, the analysis repeats
/// it, and either may be the one a legacy row filled in.
fn period_of(read: &EarningsRead) -> String {
    if read.fiscal_period.is_empty() {
        read.report().fiscal_period.clone()
    } else {
        read.fiscal_period.clone()
    }
}

/// The filing's own identity line: who filed what, when, and whether the
/// figures cleared the check against the filing text.
fn meta_line(read: &EarningsRead, symbol: &str, width: usize, theme: &Theme) -> Line<'static> {
    let r = read.report();
    let mut parts = Vec::new();
    if !r.company.is_empty() {
        parts.push(r.company.clone());
    }
    let filed = read.filed().map(|t| {
        t.with_timezone(&Local)
            .format("%-d %b %Y %H:%M")
            .to_string()
    });
    parts.push(match filed {
        Some(when) => format!("{} filed {when}", read.form()),
        None => read.form().to_string(),
    });
    if let Some(end) = r.period_end.as_deref().filter(|e| !e.is_empty()) {
        parts.push(format!("period end {end}"));
    }
    // Share classes share a filing: a GOOGL request answers with the read
    // filed under GOOG, and the line says so rather than looking wrong.
    let filed_under = [read.ticker.as_str(), r.ticker.as_str()]
        .into_iter()
        .find(|t| !t.is_empty());
    if let Some(class) = filed_under.filter(|t| *t != symbol) {
        parts.push(format!("filed under {class}"));
    }
    parts.push(
        if r.numbers_verified_from_document {
            "numbers verified"
        } else {
            "numbers not verified"
        }
        .to_string(),
    );
    Line::from(Span::styled(
        ellipsize(&format!("  {}", parts.join(" · ")), width),
        Style::new().fg(theme.accent),
    ))
}

/// Widths of the figure columns, measured on the text that will actually be
/// printed. A column whose every cell is empty disappears, which is what
/// keeps a filing with no comparisons (a foreign issuer's first 6-K) as
/// clean as one carrying all of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cols {
    pub name: usize,
    /// value, prior quarter, prior year, q/q, y/y. Zero means the column is
    /// not printed at all.
    pub cells: [usize; 5],
}

/// Headers of the figure columns, in render order.
const CELL_HEADERS: [&str; 5] = ["value", "prior Q", "prior Y", "q/q", "y/y"];
const METRICS_HEADER: &str = "Key metrics";

/// The printable cells of one metric, in the same order as `CELL_HEADERS`.
fn metric_cells(m: &KeyMetric) -> [String; 5] {
    let figure = |v: &Option<String>| {
        v.as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(short_metric)
            .unwrap_or_default()
    };
    let change = |v: &Option<String>| {
        v.as_deref()
            .filter(|c| !c.trim().is_empty())
            .map(signed_change)
            .unwrap_or_default()
    };
    [
        short_metric(&m.value),
        figure(&m.prior_quarter),
        figure(&m.prior_year),
        change(&m.qoq_change),
        change(&m.yoy_change),
    ]
}

pub fn metric_columns(metrics: &[KeyMetric], inner: usize) -> Cols {
    let rows: Vec<[String; 5]> = metrics.iter().map(metric_cells).collect();
    // Even in a tiny pane, reserve one cell for the name and two for the gap.
    let cap = inner.saturating_sub(3).clamp(1, CELL_MAX);
    let mut cells = [0usize; 5];
    for (i, w) in cells.iter_mut().enumerate() {
        let longest = rows.iter().map(|r| r[i].width()).max().unwrap_or(0);
        *w = if longest == 0 {
            0
        } else {
            longest.max(CELL_HEADERS[i].len()).min(cap)
        };
    }
    // The name column is sized to the longest name, not to the pane: a wide
    // terminal must not push the figures half a screen away from the row
    // they belong to. It only shrinks when the pane is too narrow to hold
    // the table, and then the figure columns start dropping — the prior
    // periods first (the changes carry the same story in less space), and
    // never the value itself.
    let longest_name = metrics
        .iter()
        .map(|m| m.name.width())
        .max()
        .unwrap_or(NAME_MIN)
        .max(CELL_HEADERS[0].len());
    let mut droppable = [2usize, 1, 3, 4].into_iter();
    let name = loop {
        let used: usize = cells.iter().filter(|w| **w > 0).map(|w| w + 2).sum();
        let room = inner.saturating_sub(used);
        if room >= longest_name {
            break longest_name.max(METRICS_HEADER.len()).min(room);
        }
        if room >= NAME_MIN {
            break room;
        }
        match droppable.next() {
            Some(i) => cells[i] = 0,
            None => break room.max(1),
        }
    };
    Cols { name, cells }
}

/// The metrics table: a basis sub-heading whenever the basis changes, then
/// one row per metric. Changes are printed, never colored: whether a rise is
/// good depends on the metric, and the filing does not say.
fn metric_lines(metrics: &[KeyMetric], width: usize, theme: &Theme) -> Vec<Line<'static>> {
    let mut lines = vec![Line::from("")];
    if metrics.is_empty() {
        lines.push(Line::from("  no metric table in this filing").style(theme.subtle()));
        return lines;
    }
    // The table is indented like the prose around it.
    let pad = "  ";
    let cols = metric_columns(metrics, width.saturating_sub(pad.len()));
    let shown: Vec<(usize, usize)> = cols
        .cells
        .iter()
        .enumerate()
        .filter(|(_, w)| **w > 0)
        .map(|(i, w)| (i, *w))
        .collect();

    let heading = if cols.name < METRICS_HEADER.len() {
        "Metric"
    } else {
        METRICS_HEADER
    };
    let mut header = format!("{pad}{:<w$}", ellipsize(heading, cols.name), w = cols.name);
    for (i, w) in &shown {
        header.push_str(&format!("  {:>w$}", ellipsize(CELL_HEADERS[*i], *w), w = w));
    }
    lines.push(Line::from(Span::styled(
        header,
        Style::new().fg(theme.accent),
    )));

    let mut basis = String::new();
    for (n, m) in metrics.iter().enumerate() {
        if m.basis != basis {
            basis.clone_from(&m.basis);
            // "other" is the catch-all a filing without a GAAP split gets;
            // labelling every row with it would be noise.
            if !basis.is_empty() && basis != "other" {
                lines.push(Line::from(Span::styled(
                    format!("{pad}{basis}"),
                    Style::new().fg(theme.accent),
                )));
            }
        }
        // Banded rows: thirty numeric lines need something for the eye to
        // follow from a name across to its figures, and a leader of dots
        // carries it the rest of the way. Muted text also works with the
        // default ANSI palette, whose background belongs to the terminal.
        let style = if n % 2 == 1 {
            theme.subtle()
        } else {
            Style::new()
        };
        let cells = metric_cells(m);
        let name = ellipsize(&m.name, cols.name);
        let mut figures = String::new();
        let mut overflow = Vec::new();
        for &(i, w) in &shown {
            let mut figure = cells[i].as_str();
            if figure.width() > w {
                // A clipped figure can lose its scale, sign or decimal part.
                // Keep the other columns aligned and give this one a full line.
                overflow.push((CELL_HEADERS[i], figure));
                figure = "↓";
            }
            figures.push_str(&" ".repeat(2 + w - figure.width()));
            figures.push_str(figure);
        }
        lines.push(Line::from(vec![
            Span::styled(format!("{pad}{name}"), style),
            Span::styled(leader(name.width(), cols.name), theme.subtle()),
            Span::styled(figures, style),
        ]));
        for (label, figure) in overflow {
            let text = format!("{label}  {figure}");
            let indent = "    ";
            let room = width.saturating_sub(indent.len());
            if text.width() <= room {
                lines.push(prefixed(&text, indent, Some(style)));
            } else {
                for mut line in super::wrap_text(&text, room as u16, style) {
                    line.spans.insert(0, Span::raw(indent));
                    lines.push(line);
                }
            }
        }
    }
    lines
}

/// Fill from the end of a metric name to its first figure. The dots keep a
/// fixed parity, so they line up down the table instead of shimmering, and
/// a gap too small to need guiding stays blank.
fn leader(used: usize, name_w: usize) -> String {
    let gap = name_w.saturating_sub(used);
    if gap < 6 {
        return " ".repeat(gap);
    }
    (0..gap)
        .map(|i| {
            // A space either side, so the dots never touch the name they
            // start from or the figure they run to.
            if (used + i).is_multiple_of(2) && i > 1 && i + 2 < gap {
                '·'
            } else {
                ' '
            }
        })
        .collect()
}

/// Section heading, styled like the card's.
fn section(title: &str, theme: &Theme) -> Line<'static> {
    Line::from(Span::styled(
        format!("  {title}"),
        Style::new()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
    ))
}

/// Wrap prose with a hanging indent: `indent` prefixes the first line and
/// its width prefixes the rest, so a bullet stays a bullet. Lines stop at a
/// readable measure rather than at the pane edge: a paragraph running the
/// full width of a 250-column terminal is a paragraph nobody reads.
fn wrap(text: &str, width: usize, indent: &str, style: Option<Style>) -> Vec<Line<'static>> {
    let hang = " ".repeat(indent.chars().count());
    let room = width
        .min(PROSE_MAX)
        .saturating_sub(indent.chars().count())
        .max(8);
    let mut out: Vec<Line<'static>> = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > room {
            out.push(prefixed(
                &line,
                if out.is_empty() { indent } else { &hang },
                style,
            ));
            line.clear();
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        out.push(prefixed(
            &line,
            if out.is_empty() { indent } else { &hang },
            style,
        ));
    }
    out
}

fn prefixed(text: &str, indent: &str, style: Option<Style>) -> Line<'static> {
    let full = format!("{indent}{text}");
    match style {
        Some(s) => Line::from(Span::styled(full, s)),
        None => Line::from(full),
    }
}

/// The next couple of scheduled macro releases, as one line. Only the high
/// tier: a month holds four of those and twenty of everything else.
pub fn ahead_line(events: &[CalendarEvent], now: DateTime<Utc>) -> String {
    let mut parts = Vec::new();
    for e in events {
        if e.importance != "high" || e.schedule_status == "cancelled" || e.phase != "upcoming" {
            continue;
        }
        let Some(at) = e.scheduled().filter(|at| *at >= now) else {
            continue;
        };
        let days = (at.date_naive() - now.date_naive()).num_days();
        let when = at.with_timezone(&Local).format("%-d %b").to_string();
        // The parenthetical spelling ("CPI (Consumer Price Index)") is for
        // a page with room; the strip is one line.
        let title = e
            .title
            .split_once(" (")
            .map_or(e.title.as_str(), |(t, _)| t);
        let mut part = match days {
            0 => format!("{title} today"),
            1 => format!("{title} {when} (tomorrow)"),
            n => format!("{title} {when} ({n}d)"),
        };
        let mut notes = Vec::new();
        if e.has_sep {
            notes.push("projections");
        }
        if e.press_conference_at.is_some() {
            notes.push("press conference");
        }
        // An inferred date comes from the agency's published cadence, not
        // from its calendar, and the strip says so rather than implying the
        // date is printed somewhere.
        if e.schedule_basis == "inferred" {
            notes.push("estimated");
        }
        if e.schedule_status == "postponed" {
            notes.push("postponed");
        }
        if !notes.is_empty() {
            part.push_str(&format!(" · {}", notes.join(", ")));
        }
        parts.push(part);
        if parts.len() == 2 {
            break;
        }
    }
    parts.join("  ·  ")
}

/// The article page of the read on screen, for the Open key.
pub fn open_url(app: &App) -> Option<String> {
    app.shown_earnings()?.alphai_url()
}

fn calendar_banner(app: &App) -> Option<String> {
    let target = app.earnings_target.as_ref()?;
    if target.refresh_pending
        && let Some(error) = app.report_calendar.paused.as_deref().or_else(|| {
            app.report_calendar
                .slots
                .iter()
                .find(|s| {
                    s.window == crate::app::report_calendar::Window::Near
                        && s.request.tickers.contains(&target.symbol)
                })
                .and_then(|s| s.error.as_deref())
        })
    {
        return Some(format!(
            "Calendar update failed · r to retry · read pending · {error}"
        ));
    }
    if target.no_longer_listed {
        return Some("Calendar event is no longer listed · showing the available read".into());
    }
    if let Some(pointer) = &target.event.report_read {
        let newer = app
            .earnings
            .get(&target.symbol)
            .and_then(|s| s.data.latest())
            .filter(|r| r.uid != pointer.uid)
            .map_or(String::new(), |r| {
                format!(" · newer read: {}", period_of(r))
            });
        return Some(format!(
            "Opened from Calendar · {}{newer}",
            pointer.fiscal_period
        ));
    }
    let showing = app
        .shown_earnings()
        .map_or(String::new(), |r| format!(" · showing {}", period_of(r)));
    if target.event.status == alphai::ReportStatus::Reported {
        if app
            .current_target_event()
            .is_some_and(|e| e.report_read.is_some())
        {
            return Some(format!("Read available · r to open{showing}"));
        }
        let at = target.event.reported_at.map_or_else(
            || "time unavailable".into(),
            |at| format!("{} ET", crate::market::et_time(at).format("%H:%M")),
        );
        Some(format!("Filing landed {at} · read pending{showing}"))
    } else {
        Some(format!(
            "Opened from Calendar · reports {} {}{showing}",
            target.event.report_date,
            target.event.session_label()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn earnings_metrics_keep_thousands_and_comparisons_in_the_row() {
        let metrics = [KeyMetric {
            name: "Revenue".into(),
            value: "$123,456,789 thousand".into(),
            prior_year: Some("$98,765,432 thousand".into()),
            prior_quarter: Some("$115,844 million".into()),
            ..Default::default()
        }];
        for width in [78, 108, 158] {
            let lines = metric_lines(&metrics, width, &Theme::default());
            let row = lines.last().unwrap().to_string();
            assert!(
                row.contains("$123,456,789K  $115,844M  $98,765,432K"),
                "{row}"
            );
            assert!(lines.iter().all(|line| line.width() <= width));
        }
    }

    #[test]
    fn earnings_metrics_preserve_oversized_figures_with_their_period() {
        let metrics = [KeyMetric {
            name: "Revenue".into(),
            value: "NT$123,456,789.01 thousand".into(),
            prior_year: Some("NT$112,345,678.90 thousand".into()),
            ..Default::default()
        }];
        for width in [48, 78, 158] {
            let lines = metric_lines(&metrics, width, &Theme::default());
            let text = lines
                .iter()
                .map(Line::to_string)
                .collect::<Vec<_>>()
                .join("\n");
            assert!(text.contains("value  NT$123,456,789.01K"), "{text}");
            assert!(text.contains("prior Y  NT$112,345,678.90K"), "{text}");
            assert!(lines.iter().all(|line| line.width() <= width), "{text}");
        }

        // A single unbroken number can be wider than a tmux pane.
        for width in [16, 20, 24] {
            let lines = metric_lines(&metrics, width, &Theme::default());
            let text = lines.iter().map(Line::to_string).collect::<String>();
            assert!(text.contains('↓'), "{text}");
            assert!(
                text.replace(' ', "").contains("NT$123,456,789.01K"),
                "{text}"
            );
            assert!(lines.iter().all(|line| line.width() <= width), "{text}");
        }
    }
}
