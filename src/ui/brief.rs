//! Morning Brief in Summary. The list, text and chart follow the same item
//! in a single ranked snapshot. Neither cursor movement nor resizing fetches.

use chrono::{DateTime, Utc};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

use super::hits::{ListKind, Mark, Scroll};
use super::marked::{self, Marked};
use super::{Hint, brief_chart, ellipsize, keycap, news, pad_right, wrap_text};
use crate::alphai::brief::{self, Snapshot};
use crate::app::brief::{Item, items};
use crate::app::{App, web_page};
use crate::keymap::Action;
use crate::{market, portfolio};

pub(super) fn hints(app: &App) -> &'static [Hint] {
    if !app.alphai_enabled {
        const EMPTY: &[Hint] = &[
            Hint::act(&[Action::Brief], "hide brief"),
            Hint::act(&[Action::Open], "connect"),
            Hint::act(&[Action::Settings], "settings"),
        ];
        return EMPTY;
    }
    const HINTS: &[Hint] = &[
        Hint::act(&[Action::Brief], "hide brief"),
        Hint::act(&[Action::Up, Action::Down], "event"),
        Hint::act(&[Action::Left, Action::Right], "section"),
        Hint::act(&[Action::Refresh], "refresh"),
        Hint::act(&[Action::PageUp, Action::PageDown], "scroll"),
        Hint::act(&[Action::NextPreset], "preset"),
        Hint::act(&[Action::Help], "help"),
    ];
    HINTS
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Placement {
    Standalone,
    Sidebar,
}

pub(super) fn render(f: &mut Frame, area: Rect, app: &mut App, placement: Placement) {
    if area.is_empty() {
        return;
    }
    // The sidebar already has this control above the price cards. Keep it
    // reachable without a footer even while loading or waiting for a key.
    let mut spans = Vec::new();
    let mut pills = keycap::Pills::new();
    if placement == Placement::Standalone {
        super::summary::brief_button(app, &mut spans, &mut pills, "hide brief");
    }
    let button = Line::from(spans);
    if button.width() > 0 && button.width() + 18 <= usize::from(area.width) {
        let width = button.width() as u16;
        let x = area.right() - width - 1;
        render_body(f, area, app, placement, x - area.x);
        f.render_widget(button, Rect::new(x, area.y, width, 1));
        app.hits
            .buttons
            .extend(keycap::place(pills, x, area.y, area.right()));
    } else {
        render_body(f, area, app, placement, area.width);
    }
}

fn render_body(f: &mut Frame, area: Rect, app: &mut App, placement: Placement, title_width: u16) {
    if !app.alphai_enabled {
        news::render_connect(f, area, app, "Morning Brief");
        return;
    }
    let theme = app.theme;
    let Some(data) = app.brief.data.as_deref() else {
        let panel = theme.panel_titled(" Morning Brief ");
        if brief::askable(&app.symbols).is_empty() {
            f.render_widget(
                Paragraph::new("No watchlist symbols eligible for news.").block(panel),
                area,
            );
        } else if app.brief_needs_refresh() {
            let key = app.keymap.labels(&[Action::Refresh]);
            f.render_widget(
                Paragraph::new(format!(
                    "Watchlist changed. Press {key} to update the brief."
                ))
                .block(panel),
                area,
            );
        } else {
            news::render_gate_with(f, area, &panel, app, brief::KEY, true);
        }
        return;
    };
    let now = app.now();
    let mut body = area;
    let mut heading = header(app, data, now, title_width, area.width, placement);
    for notice in notices(app, data) {
        let style = theme.subtle().bold();
        if placement == Placement::Sidebar
            && heading[0].width() + notice.width() + 2 <= usize::from(area.width)
        {
            heading[0].push_span(Span::styled(format!(" ·{notice}"), style));
        } else if heading.len() + 3 < usize::from(area.height) {
            heading.push(Line::styled(ellipsize(&notice, area.width.into()), style));
        }
    }
    for line in heading {
        if body.is_empty() {
            break;
        }
        f.render_widget(line, Rect { height: 1, ..body });
        body.height -= 1;
        body.y += 1;
    }
    let Some(item) = items(data).nth(app.brief.selected) else {
        f.render_widget(
            Paragraph::new(vec![
                Line::from(""),
                Line::from("No news or SEC filings in this window."),
                Line::styled("No confirmed earnings dates on file.", theme.subtle()),
            ])
            .centered()
            .block(theme.panel_titled(" Watchlist ")),
            body,
        );
        return;
    };
    let [list, detail] = if placement == Placement::Sidebar {
        // The text stays below the headlines even when the sidebar is
        // wide enough to fit a standalone brief. Paging scrolls only text.
        let text_h = (body.height / 3).clamp(9, 14);
        Layout::vertical([Constraint::Min(0), Constraint::Length(text_h)]).areas(body)
    } else if body.width >= 76 {
        Layout::horizontal([Constraint::Percentage(48), Constraint::Min(0)]).areas(body)
    } else if body.height >= 10 {
        Layout::vertical([
            Constraint::Length((body.height * 2 / 5).max(5)),
            Constraint::Min(0),
        ])
        .areas(body)
    } else {
        [body, Rect::default()]
    };
    let mut top = app.brief.list_top;
    let (rows, hits) = list_rows(app, data, list, now, &mut top);
    app.brief.list_top = top;
    let mut panel = theme.panel_active(true).title(theme.heading(" Watchlist "));
    if list.width >= 26 {
        panel = panel.title(
            Line::styled(
                format!(" {}/{} ", app.brief.selected + 1, items(data).count()),
                theme.subtle(),
            )
            .right_aligned(),
        );
    }
    let counts = format!(
        " {} news · {} filings · {} dates ",
        data.events.len(),
        data.filings.len(),
        data.upcoming_earnings.len()
    );
    if counts.width() + 2 <= usize::from(list.width) && list.height >= 4 {
        panel = panel.title_bottom(Line::styled(counts, theme.subtle()));
    }
    f.render_widget(Paragraph::new(rows).block(panel), list);
    for (rect, idx) in hits {
        app.hits.list(rect, idx, ListKind::Brief);
    }
    if detail.is_empty() {
        return;
    }

    let ticker = app.brief_ticker().unwrap_or_default();
    let text_area = if placement == Placement::Standalone
        && let Some(event) = item.event()
        && !ticker.is_empty()
        && detail.height >= 13
        && detail.width >= 30
    {
        let chart_h = (detail.height / 2).clamp(6, 22);
        let [chart, text] =
            Layout::vertical([Constraint::Length(chart_h), Constraint::Min(0)]).areas(detail);
        brief_chart::render(f, chart, app, ticker, event.time_published);
        text
    } else {
        detail
    };
    let link = app.brief_url();
    let title = if placement == Placement::Sidebar && !ticker.is_empty() {
        format!(" {} · {ticker} ", detail_heading(item))
    } else {
        format!(" {} ", detail_heading(item))
    };
    let (panel, buttons) = keycap::heading_with_actions(
        app,
        text_area,
        &title,
        if link.is_some() {
            &[(Action::Open, "open", true)]
        } else {
            &[]
        },
        false,
    );
    let inner = panel.inner(text_area);
    app.hits.buttons.extend(buttons);
    if inner.is_empty() {
        return;
    }
    let lines = detail_lines(app, data, item, inner, link);
    let max = lines
        .len()
        .saturating_sub(inner.height.into())
        .min(u16::MAX as usize) as u16;
    app.brief.scroll = app.brief.scroll.min(max);
    let scroll = app.brief.scroll;
    let panel = if max > 0 {
        let start = usize::from(scroll);
        panel.title_bottom(
            Line::styled(
                format!(
                    " {}–{} of {} ",
                    start + 1,
                    start + usize::from(inner.height),
                    lines.len()
                ),
                theme.subtle(),
            )
            .right_aligned(),
        )
    } else {
        panel
    };
    marked::record_lines(&mut app.hits, &lines, inner, scroll);
    app.hits.scrolls.push((text_area, Scroll::Brief));
    let text = lines.into_iter().map(|l| l.line).collect::<Vec<_>>();
    f.render_widget(
        Paragraph::new(text).block(panel).scroll((scroll, 0)),
        text_area,
    );
}

fn detail_lines(
    app: &App,
    data: &Snapshot,
    item: Item<'_>,
    area: Rect,
    link: Option<String>,
) -> Vec<Marked> {
    let theme = &app.theme;
    let width = area.width;
    let main = Style::new().fg(theme.text);
    let mut lines = Vec::new();
    let wrap = |text: &str, style| wrap_text(text, width, style).into_iter().map(Marked::from);
    match item {
        Item::Story(event) | Item::Filing(event) => {
            for line in wrap_text(&event.title, width, main.bold()) {
                let mut title = Marked::default();
                if let Some(url) = &link {
                    title.push_marked(line.to_string(), main.bold(), Mark::Page(url.clone()));
                } else {
                    title.line = line;
                }
                lines.push(title);
            }
            let at = market::et_time(event.time_published);
            let mut meta = vec![(format!("{} ET", at.format("%b %d %H:%M")), None)];
            if !event.source_domain.is_empty() {
                meta.push((
                    event.source_domain.clone(),
                    web_page(&event.url).map(Mark::Page),
                ));
            }
            if (1..=10).contains(&event.relevance_score) {
                meta.push((format!("score {}/10", event.relevance_score), None));
            }
            lines.extend(marked::flow(meta, width, theme));
            if area.height >= 8 {
                lines.push(Marked::default());
            }
            if event.summary.trim().is_empty() {
                lines.extend(wrap("No summary available.", theme.subtle()));
            } else {
                lines.extend(wrap(&event.summary, main));
            }
            if event.matched_tickers.len() > 1
                || !event.matched_tickers.contains(&app.focused_symbol())
            {
                lines.push(Marked::default());
                lines.extend(wrap(
                    &format!("Matched: {}", event.matched_tickers.join(", ")),
                    theme.subtle(),
                ));
            }
        }
        Item::Earnings(date) => {
            let when = date.report_date.format("%A, %B %-d, %Y");
            lines.extend(wrap(&format!("{} · {when}", date.ticker), main.bold()));
            let days = (date.report_date - market::et_time(data.generated_at).date()).num_days();
            let relative = match days {
                ..=-1 => "Past date".into(),
                0 => "Today".into(),
                1 => "Tomorrow".into(),
                n => format!("In {n} days"),
            };
            lines.extend(wrap(
                &format!("{relative} as of this brief · date only"),
                theme.subtle(),
            ));
            let mut related = data
                .events
                .iter()
                .chain(&data.filings)
                .filter(|e| e.ticker(std::slice::from_ref(&date.ticker)).is_some())
                .peekable();
            if related.peek().is_some() {
                lines.push(Marked::default());
                lines.push(theme.heading("Also in this brief").into());
                for event in related {
                    lines.extend(wrap(&event.title, main));
                    lines.push(Marked::default());
                }
            }
        }
    }
    lines
}

fn detail_heading(item: Item<'_>) -> &'static str {
    match item {
        Item::Story(_) => "Top story",
        Item::Filing(e) => match e.source_type.as_str() {
            "sec_form4" => "Form 4",
            "sec_form8k" => "8-K",
            "sec_form6k" => "6-K",
            _ => "SEC filing",
        },
        Item::Earnings(_) => "Confirmed earnings",
    }
}

/// The portfolio belongs above the price grid when the brief is a sidebar.
pub(super) fn portfolio_line(app: &App, now: DateTime<Utc>, room: usize) -> Line<'static> {
    let theme = &app.theme;
    let mut right = Line::default();
    if !app.positions.is_empty() {
        let mut count = 0;
        let mut currencies = std::collections::BTreeMap::new();
        let mut cached = false;
        let totals = portfolio::totals(
            app.positions.iter().map(|pos| {
                let quote = app.data.get(&pos.symbol).map(|d| &d.quote);
                if let Some(q) = quote
                    && let Some(day) = pos.day_pnl(q, now)
                {
                    count += 1;
                    cached |= app.from_cache.contains_key(&pos.symbol);
                    *currencies
                        .entry(q.currency.as_deref().unwrap_or(""))
                        .or_insert(0.0) += day;
                }
                (pos, quote)
            }),
            now,
        );
        right.push_span(Span::styled("Portfolio today ", theme.subtle()));
        // A percentage over a sum of unrelated currencies has no meaning.
        if currencies.is_empty() {
            right.push_span("unavailable");
        }
        for (i, (currency, day)) in currencies.iter().enumerate() {
            if i > 0 {
                right.push_span(Span::styled(" · ", theme.subtle()));
            }
            let color = super::chart::move_color(Some(*day), theme);
            let mut amount = portfolio::fmt_signed(*day);
            if !currency.is_empty() {
                amount.push_str(&format!(" {currency}"));
            } else if currencies.len() > 1 {
                amount.push_str(" ?");
            }
            right.push_span(Span::styled(amount, Style::new().fg(color).bold()));
        }
        if cached {
            right.push_span(Span::styled(" cached", theme.subtle()));
        }
        if count > 0 && count < totals.total {
            right.push_span(Span::styled(
                format!(" ({count}/{})", totals.total),
                theme.subtle(),
            ));
        } else if currencies.len() == 1
            && let Some(pct) = totals.day_pnl_pct()
        {
            let percent = format!(" ({pct:+.2}%)");
            if right.width() + percent.width() <= room {
                right.push_span(Span::styled(percent, theme.subtle()));
            }
        }
    }
    right
}

fn header(
    app: &App,
    data: &Snapshot,
    now: DateTime<Utc>,
    title_width: u16,
    width: u16,
    placement: Placement,
) -> Vec<Line<'static>> {
    let theme = &app.theme;
    let stamp = market::et_time(data.generated_at)
        .format("%b %d %H:%M")
        .to_string();
    let mut line = theme.heading(" Morning Brief ");
    let time = format!("· 24h · {stamp} ET");
    if line.width() + time.width() <= title_width.into() {
        line.push_span(Span::styled(time, theme.subtle()));
    }
    let right = if placement == Placement::Standalone {
        portfolio_line(
            app,
            now,
            usize::from(title_width).saturating_sub(line.width() + 2),
        )
    } else {
        Line::default()
    };
    let count = match data.tickers.len() {
        1 => " · 1 ticker".to_owned(),
        n => format!(" · {n} tickers"),
    };
    if line.width() + count.width() + right.width() + 2 <= title_width.into() {
        line.push_span(Span::styled(count, theme.subtle()));
    }
    if right.width() == 0 {
        return vec![line];
    }
    if line.width() + right.width() + 2 <= title_width.into() {
        line.push_span(" ".repeat(usize::from(title_width) - line.width() - right.width() - 1));
        line.spans.extend(right.spans);
        vec![line]
    } else if right.width() <= width.into() {
        vec![line, right]
    } else {
        vec![
            line,
            Line::styled(" Portfolio · see 8 for details", theme.subtle()),
        ]
    }
}

fn notices(app: &App, data: &Snapshot) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(err) = app.alphai_errors.get(brief::KEY) {
        out.push(format!(" Refresh failed · showing previous brief · {err}"));
    } else if app.is_loading(brief::KEY) {
        out.push(" Refreshing…".into());
    }
    let mut coverage = Vec::new();
    if data.events_truncated {
        coverage.push("top news only".to_owned());
    }
    if data.filings_truncated {
        coverage.push("top filings only".to_owned());
    }
    let asked = app.brief.asked_count();
    let skipped = app.symbols.len().saturating_sub(asked);
    if skipped > 0 {
        let cap = if asked == brief::MAX_TICKERS {
            " (100 max)"
        } else {
            ""
        };
        coverage.push(format!("{skipped} skipped{cap}"));
    }
    if !data.unknown_tickers.is_empty() {
        coverage.push(format!("unknown: {}", data.unknown_tickers.join(", ")));
    }
    if !coverage.is_empty() {
        out.push(format!(" {}", coverage.join(" · ")));
    }
    out
}

/// Only visible rows need title fitting. The first row can be a continuation
/// of a long section, so keep its label pinned while its rows scroll.
fn list_rows(
    app: &App,
    data: &Snapshot,
    area: Rect,
    now: DateTime<Utc>,
    top: &mut usize,
) -> (Vec<Line<'static>>, Vec<(Rect, usize)>) {
    let inner = app.theme.panel().inner(area);
    let w = usize::from(inner.width);
    let h = usize::from(inner.height);
    let mut lines = Vec::new();
    let mut hits = Vec::new();
    if w == 0 || h == 0 {
        return (lines, hits);
    }
    let sections = [
        ("Top news", data.events.len()),
        ("SEC filings", data.filings.len()),
        ("Confirmed earnings", data.upcoming_earnings.len()),
    ];
    let mut entries = items(data).enumerate();
    let mut rows = vec![];
    for (name, count) in sections {
        if count == 0 {
            continue;
        }
        rows.push((name, count, None));
        rows.extend(
            entries
                .by_ref()
                .take(count)
                .map(|row| (name, count, Some(row))),
        );
    }
    let selected = rows
        .iter()
        .position(|(_, _, row)| row.is_some_and(|(i, _)| i == app.brief.selected))
        .unwrap_or(0);
    *top = if h < 3 {
        selected
    } else if rows.len() <= h {
        0
    } else {
        // Keep visible items under the mouse. Allow a row for the pinned
        // section name, and fill the space below the cursor on resize.
        let last = rows.len() + 1 - h;
        (*top).clamp((selected + 2).saturating_sub(h), selected.min(last))
    };
    // When the whole list fits, spend spare rows on the rest of the headlines.
    let mut spare = h.saturating_sub(rows.len());
    let mut active = "";
    for &(name, count, row) in &rows[*top..] {
        if name != active && h >= 3 {
            active = name;
            lines.push(app.theme.heading(format!("  {name} · {count}")));
        }
        if lines.len() == h {
            break;
        }
        let Some((i, item)) = row else {
            continue;
        };
        let row_rect = Rect::new(inner.x, inner.y + lines.len() as u16, inner.width, 1);
        hits.push((row_rect, i));
        let row = row_lines(app, item, i == app.brief.selected, w, now, spare > 0);
        if row.len() == 2 {
            spare -= 1;
            hits.push((
                Rect {
                    y: row_rect.y + 1,
                    ..row_rect
                },
                i,
            ));
        }
        lines.extend(row);
        if lines.len() == h {
            break;
        }
    }
    (lines, hits)
}

fn row_lines(
    app: &App,
    item: Item<'_>,
    selected: bool,
    width: usize,
    now: DateTime<Utc>,
    roomy: bool,
) -> Vec<Line<'static>> {
    let theme = &app.theme;
    let label = if selected {
        app.brief_ticker()
    } else {
        item.ticker(&app.symbols)
    }
    .unwrap_or("?");
    let (mark, color) = news::sentiment_mark(item.event().and_then(|e| e.sentiment(label)), theme);
    let mut line = Line::from(vec![
        Span::styled(if selected { "▶ " } else { "  " }, keycap::lit_style(theme)),
        Span::styled(pad_right(label, 5), Style::new().fg(theme.text).bold()),
        Span::styled(format!(" {mark} "), color),
    ]);
    let (headline, end) = match item {
        Item::Story(e) => (e.title.clone(), super::radar::age(e.time_published, now)),
        Item::Filing(e) => (e.title.clone(), detail_heading(item).to_owned()),
        Item::Earnings(e) => (
            e.report_date.format("%a, %b %-d, %Y").to_string(),
            String::new(),
        ),
    };
    let indent = line.width();
    let available = width.saturating_sub(indent);
    let last = if !end.is_empty() && available >= end.width() + 10 {
        format!(" {end} ")
    } else {
        String::new()
    };
    let cells = available - last.width();
    let mut row = Vec::with_capacity(2);
    if cells > 0 {
        let first = if roomy && item.event().is_some() && headline.width() > cells {
            let wrapped = wrap_text(&headline, cells as u16, Style::default());
            if let Some((head, rest)) = wrapped.split_first() {
                let rest = rest
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(" ");
                row.push(Line::from(format!(
                    "{}{}",
                    " ".repeat(indent),
                    pad_right(&ellipsize(&rest, available), available)
                )));
                head.to_string()
            } else {
                String::new()
            }
        } else {
            ellipsize(&headline, cells)
        };
        line.push_span(pad_right(&first, cells));
    }
    line.push_span(Span::styled(last, theme.subtle()));
    row.insert(0, line);
    if selected {
        for line in &mut row {
            line.style = theme.selected();
        }
    }
    row
}
