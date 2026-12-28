//! The Split view's overview: every watched ticker on one line, what it is
//! worth and what is being written about it, with the selected one's chart
//! and headlines underneath.
//!
//! The news half of a line comes from one radar reading for the whole
//! watchlist, so the screen costs the same request for three tickers and
//! for thirty. Without an AlphAI key the list is the price table and the
//! rest stands.

use chrono::{DateTime, Utc};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Row, Table};

use crate::app::{App, SplitLayout};
use crate::domain::fmt_price;
use crate::keymap::Action;
use crate::portfolio::{self, fmt_signed};
use crate::ui::chart::move_color;
use crate::ui::hits::{Button, Hits, ListKind};
use crate::ui::keycap::{self, Pills};
use crate::ui::radar::{self, AGE_W, COUNT_W, PACE_W, TONE_W};
use crate::ui::{calendar, chart, ellipsize, news, split, summary, table};

const W_SYMBOL: u16 = 10;
const W_PRICE: u16 = 10;
const W_PCT: u16 = 8;
const W_PNL: u16 = 11;
const SPARK_MIN: u16 = 10;
const SPARK_MAX: u16 = 18;
const GAP: u16 = 1;
const MARKER: u16 = 2;
/// The story column takes what the others leave; under this it says too
/// little, and an optional column goes first.
const LATEST_MIN: u16 = 26;
/// What it keeps before the position and the sparkline come in.
const LATEST_COMFORT: u16 = 44;

/// Rows a chart needs to be read, its frame included.
const CHART_MIN_H: u16 = 10;
/// And a news strip: three headlines and the frame.
const STRIP_MIN_H: u16 = 5;
/// From this width the chart and the headlines sit side by side.
const SIDE_BY_SIDE: u16 = 100;
/// From this body height a long list stops at 60% and scrolls, so the
/// chart under it stays; a shorter screen is all list.
const TALL: u16 = 26;

/// What goes under the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Below {
    Nothing,
    Strip,
    /// The chart over the news, where they do not fit side by side.
    Stacked,
    ChartAndStrip,
}

pub(crate) fn render_overview(f: &mut Frame, area: Rect, app: &mut App, now: DateTime<Utc>) {
    let [line, body] = Layout::vertical([
        Constraint::Length(u16::from(area.height >= 8)),
        Constraint::Min(0),
    ])
    .areas(area);
    if line.height > 0 {
        let buttons = summary::render_day_line(f, line, app, now, &|_| layout_switch(app));
        app.hits.buttons.extend(buttons);
    }
    let (list_h, below) = split_body(body, app.symbols.len(), app.alphai_enabled);
    app.overview_bare = below == Below::Nothing;
    split::place_strip(app, !app.overview_bare);
    let [list, rest] =
        Layout::vertical([Constraint::Length(list_h), Constraint::Min(0)]).areas(body);
    if app.alphai_enabled {
        render_list(f, list, app, now);
    } else {
        table::render_table(f, list, app);
    }
    let (chart_area, strip_area) = match below {
        Below::Nothing => (None, None),
        Below::Strip => (None, Some(rest)),
        Below::Stacked => {
            let strip = (rest.height * 4 / 10).max(STRIP_MIN_H);
            let [top, bottom] =
                Layout::vertical([Constraint::Min(0), Constraint::Length(strip)]).areas(rest);
            (Some(top), Some(bottom))
        }
        Below::ChartAndStrip => {
            let [left, right] =
                Layout::horizontal([Constraint::Percentage(56), Constraint::Percentage(44)])
                    .areas(rest);
            (Some(left), Some(right))
        }
    };
    if let Some(area) = chart_area {
        let buttons = chart::render_chart(f, area, app);
        app.hits.buttons.extend(buttons);
    }
    if let Some(area) = strip_area {
        news::render_panel(f, area, app);
    }
}

/// The two Split layouts as pills behind their key.
pub(crate) fn layout_switch(app: &App) -> (Vec<Span<'static>>, Pills) {
    let mut spans = vec![Span::raw(" ")];
    let mut pills = Pills::new();
    let key = app.keymap.labels(&[Action::CycleLayout]);
    if !key.is_empty() {
        keycap::push_keycap(
            &mut spans,
            &mut pills,
            &key,
            Some(Button::Key(Action::CycleLayout)),
            &app.theme,
        );
    }
    keycap::push_choices(
        &mut spans,
        &mut pills,
        SplitLayout::ALL.iter().map(|l| {
            (
                l.name().to_string(),
                Button::SplitLayout(*l),
                *l == app.split_layout,
            )
        }),
        &app.theme,
    );
    (spans, pills)
}

/// How many rows the list gets and what the rest holds. The list comes
/// first: seeing every ticker is what the screen is for.
fn split_body(body: Rect, tickers: usize, keyed: bool) -> (u16, Below) {
    // The frame and the header row.
    let want = u16::try_from(tickers).unwrap_or(u16::MAX).saturating_add(3);
    // Without a key the strip is the way to connect one, so it stays at
    // any width.
    let beside = body.width >= SIDE_BY_SIDE || !keyed;
    let (both, needs) = if beside {
        (Below::ChartAndStrip, CHART_MIN_H)
    } else {
        (Below::Stacked, CHART_MIN_H + STRIP_MIN_H)
    };
    if want.saturating_add(needs) <= body.height {
        return (want, both);
    }
    let part = body.height * 6 / 10;
    if body.height >= TALL && body.height - part >= needs {
        return (part, both);
    }
    if want.saturating_add(STRIP_MIN_H) <= body.height {
        return (want, Below::Strip);
    }
    if body.height >= TALL {
        return (part, Below::Strip);
    }
    (body.height, Below::Nothing)
}

/// Which columns the list has room for. The symbol, the price, the day's
/// move, the news count and the tone always stay.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Columns {
    ext: bool,
    pnl: bool,
    spark: u16,
    pace: bool,
    age: bool,
    latest: u16,
}

fn columns(avail: u16, extended: bool, held: bool) -> Columns {
    let with = |on: bool, w: u16| if on { w + GAP } else { 0 };
    let fixed = W_SYMBOL + GAP + W_PRICE + GAP + W_PCT + GAP + COUNT_W + GAP + TONE_W + GAP;
    for (pnl, spark, ext, pace, age, room) in [
        (true, true, true, true, true, LATEST_COMFORT),
        (false, true, true, true, true, LATEST_COMFORT),
        (false, false, true, true, true, LATEST_MIN),
        (false, false, true, true, false, LATEST_MIN),
        (false, false, false, true, false, LATEST_MIN),
        (false, false, false, false, false, LATEST_MIN),
    ] {
        let (pnl, ext) = (pnl && held, ext && extended);
        let taken = fixed
            + with(pnl, W_PNL)
            + with(spark, SPARK_MIN)
            + with(ext, W_PCT)
            + with(pace, PACE_W)
            + with(age, AGE_W);
        if avail >= taken + room {
            let slack = avail - taken - room;
            let spark = if spark {
                SPARK_MIN + (slack / 3).min(SPARK_MAX - SPARK_MIN)
            } else {
                0
            };
            let wider = spark.saturating_sub(SPARK_MIN);
            return Columns {
                ext,
                pnl,
                spark,
                pace,
                age,
                latest: avail - taken - wider,
            };
        }
    }
    Columns {
        latest: avail.saturating_sub(fixed),
        ..Default::default()
    }
}

fn render_list(f: &mut Frame, area: Rect, app: &mut App, now: DateTime<Utc>) {
    let theme = app.theme;
    let extended = app.symbols.iter().any(|s| {
        app.data
            .get(s)
            .is_some_and(|d| d.quote.extended_price().is_some())
    });
    let held = app.symbols.iter().any(|s| app.position(s).is_some());
    let cols = columns(area.width.saturating_sub(2 + MARKER), extended, held);
    let covered = crate::alphai::radar::askable(&app.symbols);
    let rows: Vec<Row> = app
        .symbols
        .iter()
        .map(|symbol| list_row(app, symbol, covered.contains(symbol), &cols, now))
        .collect();

    let mut widths = Vec::new();
    let mut header = Vec::new();
    let mut push = |width: u16, title: Line<'static>| {
        if width > 0 {
            widths.push(Constraint::Length(width));
            header.push(Cell::from(title));
        }
    };
    let on = |shown: bool, width: u16| if shown { width } else { 0 };
    push(W_SYMBOL, Line::from("Symbol"));
    push(W_PRICE, Line::from("Price").right_aligned());
    push(W_PCT, Line::from("Δ%").right_aligned());
    push(on(cols.ext, W_PCT), Line::from("Ext Δ%").right_aligned());
    push(on(cols.pnl, W_PNL), Line::from("P&L").right_aligned());
    push(cols.spark, Line::from("Spark"));
    push(COUNT_W, Line::from("News/usual").right_aligned());
    push(on(cols.pace, PACE_W), Line::from("Pace"));
    push(TONE_W, Line::from("Tone"));
    push(cols.latest, Line::from("Lead story, last 24h"));
    push(on(cols.age, AGE_W), Line::from("Age").right_aligned());

    let (mut block, buttons) = keycap::heading_with_actions(
        app,
        area,
        &format!(" Watchlist · {} ", app.symbols.len()),
        &[
            (Action::AddTicker, "add", true),
            (Action::RemoveTicker, "remove", false),
            (Action::FindTicker, "find", true),
        ],
        !app.split_news,
    );
    app.hits.buttons.extend(buttons);
    let rows_area = Hits::rows_area(block.inner(area), 1);
    // A list cut off by the frame says how much of it is on screen.
    let shown = usize::from(rows_area.height);
    if app.symbols.len() > shown {
        block = block.title_bottom(
            Line::from(format!(" {shown} of {} on screen ", app.symbols.len()))
                .style(theme.subtle()),
        );
    }
    let key = App::watchlist_radar_key();
    block = block.title_bottom(radar::status(app, &key, area.width, now).right_aligned());
    let table = Table::new(rows, widths)
        .header(Row::new(header).style(Style::new().bold().underlined()))
        .block(block)
        .row_highlight_style(theme.selected())
        .highlight_symbol("▶ ");
    app.table_state.select(app.watchlist_cursor());
    f.render_stateful_widget(table, area, &mut app.table_state);
    app.hits
        .list(rows_area, app.table_state.offset(), ListKind::Watchlist);
}

/// What stands in for a ticker's story while the reading has none: nothing
/// may read as "no news" before the answer that says so.
pub(crate) fn no_reading(app: &App, symbol: &str, covered: bool) -> &'static str {
    let key = App::watchlist_radar_key();
    let asked = app
        .radar
        .get(&key)
        .is_some_and(|slot| slot.tickers.iter().any(|t| t == symbol));
    if asked {
        "no news found"
    } else if !covered {
        "prices only"
    } else if app.alphai_errors.contains_key(&key) {
        ""
    } else {
        "…"
    }
}

/// `covered` is whether the reading's request names the ticker: not a
/// provider's own spelling, and not past the hundredth.
fn list_row(
    app: &App,
    symbol: &str,
    covered: bool,
    cols: &Columns,
    now: DateTime<Utc>,
) -> Row<'static> {
    let theme = &app.theme;
    let right = |text: String| Line::from(text).right_aligned();
    let mut cells = vec![Cell::from(super::alerts::symbol(app, symbol))];

    // The price side: blank cells after the first where nothing has landed,
    // the news side does not wait for it.
    let data = app.data.get(symbol);
    let quote = data.map(|d| &d.quote);
    cells.push(match quote {
        Some(q) => Cell::from(right(fmt_price(q.price)))
            .style(app.price_style(symbol, Style::new().fg(theme.text))),
        None if app.errors.contains_key(symbol) => {
            Cell::from(right("error".into())).style(Style::new().fg(theme.error))
        }
        None => Cell::from(right("…".into())).style(theme.subtle()),
    });
    let change = quote.and_then(|q| q.change());
    let day = Style::new().fg(move_color(change, theme));
    cells.push(match quote {
        Some(q) => Cell::from(right(
            q.change_pct()
                .map_or("—".into(), |pct| format!("{pct:+.2}%")),
        ))
        .style(day),
        None => Cell::from(""),
    });
    if cols.ext {
        cells.push(
            match quote.and_then(|q| Some((q.extended_change_pct()?, q.extended_change()))) {
                Some((pct, change)) => Cell::from(right(format!("{pct:+.2}%")))
                    .style(Style::new().fg(move_color(change, theme))),
                None => Cell::from(""),
            },
        );
    }
    if cols.pnl {
        cells.push(match (app.position(symbol), quote) {
            (Some(p), Some(q)) => {
                let pnl = p.pnl(portfolio::price(q));
                Cell::from(right(fmt_signed(pnl)))
                    .style(Style::new().fg(move_color(Some(pnl), theme)))
            }
            _ => Cell::from(""),
        });
    }
    if cols.spark > 0 {
        let closes: Vec<f64> =
            data.map_or(Vec::new(), |d| d.candles.iter().map(|c| c.close).collect());
        // The path and not the day: a window that climbed can end on a red
        // day, and rows of solid green and red would outweigh the figures.
        // A full block would also touch the row above and run them together.
        let spark = table::spark_line(&closes, usize::from(cols.spark)).replace('█', "▇");
        cells.push(Cell::from(spark).style(theme.faint()));
    }

    let slot = app.radar.get(&App::watchlist_radar_key());
    let asked = slot.is_some_and(|slot| slot.tickers.iter().any(|t| t == symbol));
    let reading = slot.and_then(|slot| slot.data.reading(symbol));
    let mut latest = Vec::new();
    if let Some(flag) = calendar::report_flag(app, symbol, now) {
        latest.push(Span::styled(
            format!("{} · ", flag.compact),
            Style::new().fg(if flag.urgent {
                theme.warn
            } else {
                theme.accent
            }),
        ));
    }
    let width = usize::from(cols.latest);
    match reading {
        Some(r) => {
            cells.push(Cell::from(radar::count_line(r, theme)));
            if cols.pace {
                cells.push(Cell::from(radar::pace_line(r.news_z, theme)));
            }
            cells.push(Cell::from(radar::tone_line(r.sent.value, theme)));
            for note in radar::context_notes(r, now) {
                latest.push(Span::styled(
                    format!("{note} · "),
                    Style::new().fg(theme.accent),
                ));
            }
            radar::push_lead(&mut latest, r, width, theme);
        }
        None => {
            // A ticker missing from the answer had no news or is not one the
            // API follows; it does not say which, so neither does the row.
            let count = if asked { "-" } else { "" };
            cells.push(Cell::from(right(count.into())).style(theme.subtle()));
            if cols.pace {
                cells.push(Cell::from(""));
            }
            cells.push(Cell::from(""));
            let text = no_reading(app, symbol, covered);
            let used: usize = latest.iter().map(Span::width).sum();
            if width > used {
                latest.push(Span::styled(ellipsize(text, width - used), theme.faint()));
            }
        }
    }
    cells.push(Cell::from(Line::from(latest)));
    if cols.age {
        let age = reading.map_or(String::new(), |r| radar::lead_age(r, now));
        cells.push(Cell::from(right(age)).style(theme.subtle()));
    }
    Row::new(cells)
}
