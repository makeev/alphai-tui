use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::app::{App, CandleBody, ChartStyle};
use crate::config::ChartDefaults;
use crate::domain::{
    Candle, Interval, PriceFeed, Quote, Range, Sessions, TickerData, fmt_price, fmt_volume,
};
use crate::indicators;
use crate::keymap::Action;
use crate::market;
use crate::theme::Theme;
use crate::ui::hits::Button;
use crate::ui::keycap::{self, Pills, Title};
use crate::ui::{Hint, View, ViewId};
use crate::ui::{
    news_marks::{self, Spot},
    time_axis::{self, TimeAxis},
};

pub struct ChartView;

impl View for ChartView {
    fn id(&self) -> ViewId {
        ViewId::Chart
    }

    fn title(&self) -> &'static str {
        "Chart"
    }

    fn hints(&self) -> &'static [Hint] {
        const HINTS: &[Hint] = &[
            Hint::act(&[Action::Quit], "quit"),
            Hint::fixed("tab/0-9", "view"),
            Hint::act(&[Action::Up, Action::Down], "select"),
            Hint::act(&[Action::PriceAlert], "alert"),
            // One grouped hint, like the split view: five separate ones no
            // longer fit 110 columns, and the help overlay spells them out.
            Hint::act(
                &[
                    Action::ChartStyle,
                    Action::ToggleSma,
                    Action::ToggleRsi,
                    Action::ToggleVolume,
                    Action::MaType,
                    Action::NewsMarkers,
                ],
                "chart",
            ),
            // The preset's key leads the presets in the chart's title, and
            // the footer drops it while the title shows it.
            Hint::act(&[Action::NextPreset], "preset"),
            Hint::act(&[Action::Refresh], "refresh"),
            Hint::act(&[Action::Settings], "settings"),
            Hint::act(&[Action::Help], "help"),
        ];
        HINTS
    }

    fn has_chart_panel(&self) -> bool {
        true
    }

    fn render(&self, f: &mut Frame, area: Rect, app: &mut App) {
        let buttons = render_chart(f, area, app);
        app.hits.buttons.extend(buttons);
    }
}

const RSI_PANEL_HEIGHT: u16 = 8;
const VOLUME_PANEL_HEIGHT: u16 = 6;
/// The price chart never shrinks below this: the panels under it drop out
/// one by one until it fits (same graceful degradation as the split view's
/// news half).
const PRICE_MIN_HEIGHT: u16 = 12;

/// Heights of the panels under the price chart, top to bottom: (volume,
/// rsi), 0 meaning not shown. RSI reserves its space first so the height at
/// which it appears stays exactly where it has always been.
fn panel_split(height: u16, volume: bool, rsi: bool) -> (u16, u16) {
    let mut rest = height;
    let mut take = |want: u16, wanted: bool| {
        if wanted && rest >= want + PRICE_MIN_HEIGHT {
            rest -= want;
            want
        } else {
            0
        }
    };
    let rsi_h = take(RSI_PANEL_HEIGHT, rsi);
    let volume_h = take(VOLUME_PANEL_HEIGHT, volume);
    (volume_h, rsi_h)
}

/// Price chart of the selected symbol: candlesticks by default, the classic
/// close line via the `c` toggle, optional 20/100 moving average overlays
/// (`m`, simple or exponential by `e`), a volume panel (`b`) and an RSI(14)
/// panel (`i`). Shared by ChartView and SplitView.
pub fn render_chart(f: &mut Frame, area: Rect, app: &App) -> Vec<(Rect, Button)> {
    render_chart_with(f, area, app, app.show_volume, app.show_rsi, true)
}

/// The price panel alone, for the News chart layout: it shares the screen
/// with the list and the card, and the keys that toggle the lower panels
/// do not reach it there, so it keeps every row for the candles.
pub fn render_price_chart(f: &mut Frame, area: Rect, app: &App) -> Vec<(Rect, Button)> {
    render_chart_with(f, area, app, false, false, false)
}

/// The chart and the cells of its title pills for the mouse. `tools` puts
/// the indicator keys on the bottom border: where they act (Chart, Split).
fn render_chart_with(
    f: &mut Frame,
    area: Rect,
    app: &App,
    show_volume: bool,
    show_rsi: bool,
    tools: bool,
) -> Vec<(Rect, Button)> {
    let mut hits = Vec::new();
    let symbol = app.selected_symbol().to_string();

    let Some(data) = app.data.get(&symbol) else {
        let msg = match app.errors.get(&symbol) {
            Some(e) => Line::from(format!("{symbol}: {e}")).style(Style::new().fg(app.theme.error)),
            None if !app.is_polled(&symbol) => {
                Line::from(format!("{symbol}: no price, it is not on the watchlist"))
                    .style(app.theme.subtle())
            }
            None => Line::from(format!("{symbol}: loading…")).style(app.theme.subtle()),
        };
        f.render_widget(
            Paragraph::new(msg).block(app.theme.panel_titled(format!(" {symbol} "))),
            area,
        );
        return hits;
    };
    if data.candles.len() < 2 {
        f.render_widget(
            Paragraph::new(Line::from("not enough history for a chart").style(app.theme.subtle()))
                .block(app.theme.panel_titled(format!(" {symbol} "))),
            area,
        );
        return hits;
    }

    let drawn = Drawn::of(app, &symbol);
    let cut = visible_from(&data.candles, drawn.range);
    // An empty volume panel would only steal rows from the price chart:
    // finnhub synthesizes candles from ticks and carries no volume at all.
    let has_volume = show_volume && data.candles[cut..].iter().any(|c| c.volume.is_some());
    let single_venue = single_venue_volume(&data.candles);
    let (volume_h, rsi_h) = panel_split(area.height, has_volume, show_rsi);
    let [price_area, volume_area, rsi_area] = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(volume_h),
        Constraint::Length(rsi_h),
    ])
    .areas(area);

    let geom = render_price_candles(
        f, price_area, app, &symbol, data, drawn, cut, tools, &mut hits,
    );
    if let Some(geom) = geom {
        if volume_h > 0 {
            render_volume_candles(f, volume_area, &geom, single_venue, &app.chart, &app.theme);
        }
        if rsi_h > 0 {
            render_rsi(f, rsi_area, data, cut, &geom, &app.chart, &app.theme);
        }
    }
    hits
}

/// The window the chart draws a ticker's rows on: the one they were fetched
/// for, which lags the keys until the poller answers (`App::chart_window`).
#[derive(Clone, Copy)]
struct Drawn {
    range: Range,
    interval: Interval,
    sessions: Sessions,
    /// Another window is on its way; the title says which.
    pending: bool,
}

impl Drawn {
    fn of(app: &App, symbol: &str) -> Self {
        let ((range, interval, sessions), pending) = app.chart_window(symbol);
        Self {
            range,
            interval,
            sessions,
            pending,
        }
    }
}

/// Index of the first candle inside the visible window. Sources fetch extra
/// history for indicator warm-up (`domain::fetch_range`); the chart renders
/// only the trailing `range` worth, anchored on the newest candle so a
/// closed market still shows the last session. Indicators keep the full
/// series and are sliced with the same offset.
pub(crate) fn visible_from(candles: &[Candle], range: Range) -> usize {
    let Some(last) = candles.last() else { return 0 };
    let cutoff = last.ts - range.secs();
    let cut = candles.partition_point(|c| c.ts <= cutoff);
    // Never trim below a drawable pair of candles.
    cut.min(candles.len().saturating_sub(2))
}

/// Columns of the plot kept free right of the newest candle (`[chart]
/// right_margin_pct`). The candle zone always keeps at least 2 columns.
fn margin_cols(width: u16, pct: u16) -> u16 {
    (width as u32 * pct as u32 / 100).min(width.saturating_sub(2) as u32) as u16
}

/// Color for a price move. Split out of `dir_color` so a view can color a
/// move the quote does not carry as its headline change, such as the rail's
/// extended-hours print.
pub(crate) fn move_color(change: Option<f64>, theme: &Theme) -> Color {
    match change {
        Some(c) if c < 0.0 => theme.down,
        Some(_) => theme.up,
        None => theme.flat,
    }
}

pub(crate) fn dir_color(q: &Quote, theme: &Theme) -> Color {
    move_color(q.change(), theme)
}

/// Legend labels appear only for average lines that actually have points on
/// screen: an average needs `period` candles of history, which short series
/// (finnhub's growing synthetic one, thin symbols) may not have yet.
/// A pending window is named too, so the old rows are not read as the new
/// preset's. The quote is repeated only when there is no rail on screen.
fn chart_title(
    symbol: &str,
    data: &TickerData,
    app: &App,
    drawn: Drawn,
    show_quote: bool,
    width: u16,
    note: Option<&str>,
) -> Title {
    let (q, theme) = (&data.quote, &app.theme);
    let mut spans = vec![Span::styled(
        format!(" {symbol} "),
        Style::new().fg(theme.accent).bold(),
    )];
    if show_quote {
        spans.push(Span::styled("quote ", theme.subtle()));
        spans.push(Span::styled(
            format!("{} ", fmt_price(q.price)),
            app.price_style(symbol, Style::new().fg(theme.text).bold()),
        ));
        if let Some(currency) = q.currency.as_deref().filter(|c| !c.is_empty()) {
            spans.push(Span::styled(format!("{currency} "), theme.subtle()));
        }
        if let (Some(change), Some(pct)) = (q.change(), q.change_pct()) {
            spans.push(Span::styled(
                format!("{change:+.2} ({pct:+.2}%) "),
                Style::new().fg(dir_color(q, theme)),
            ));
        }
    }
    // Every preset as a pill where the title has room for them and for the
    // session switch after them, else the current one behind its key.
    let room = usize::from(width.saturating_sub(2));
    let build = |all_presets: bool| {
        let (mut spans, mut pills) = (spans.clone(), Pills::new());
        push_presets(&mut spans, &mut pills, app, all_presets);
        push_window_state(&mut spans, app, symbol, drawn, note);
        let mut with_ext = (spans.clone(), pills.clone());
        push_ext(&mut with_ext.0, &mut with_ext.1, app, symbol, data, drawn);
        (spans, pills, with_ext)
    };
    let width_of = |spans: &[Span]| spans.iter().map(Span::width).sum::<usize>();
    let (mut spans, mut pills) = {
        let (spans, pills, with_ext) = build(true);
        if width_of(&with_ext.0) <= room {
            with_ext
        } else {
            let (narrow, narrow_pills, narrow_ext) = build(false);
            if width_of(&narrow_ext.0) <= room {
                narrow_ext
            } else if width_of(&spans) <= room {
                (spans, pills)
            } else {
                (narrow, narrow_pills)
            }
        }
    };
    if app.show_sma {
        for (period, color) in [
            (app.chart.sma_fast, theme.sma_fast),
            (app.chart.sma_slow, theme.sma_slow),
        ] {
            if data.candles.len() >= period {
                push_title_span(
                    &mut spans,
                    Span::styled(
                        format!("{}{period} ", app.ma_type.label()),
                        Style::new().fg(color),
                    ),
                    width,
                );
            }
        }
    }
    pills.retain(|(at, w, _)| usize::from(at + w) <= room);
    (Line::from(spans), pills)
}

/// The chart presets behind the key that cycles them: all of them as pills
/// (a click picks one), or only the current window. A window outside the
/// table (`-r 3mo`) is lit on its own ahead of them.
fn push_presets(spans: &mut Vec<Span<'static>>, pills: &mut Pills, app: &App, all: bool) {
    let theme = &app.theme;
    spans.push(Span::styled("· ", theme.faint()));
    let key = app.keymap.labels(&[Action::NextPreset]);
    let cycle = Some(Button::Key(Action::NextPreset));
    if !key.is_empty() {
        keycap::push_keycap(spans, pills, &key, cycle, theme);
    }
    let current = (app.range, app.interval);
    let presets = &app.chart.presets;
    // A range alone names a preset unless two presets share it.
    let unique = presets
        .iter()
        .all(|p| presets.iter().filter(|o| o.0 == p.0).count() == 1);
    let name = |(range, interval): (Range, Interval), lit: bool| {
        if lit || !unique {
            format!("{}/{}", range.as_str(), interval.as_str())
        } else {
            range.as_str().to_string()
        }
    };
    // The window is the one title choice that keeps its fill: it is the
    // state of the main panel, where the others filter a side one.
    let lit = keycap::filled_style(theme);
    if all {
        if !presets.contains(&current) {
            spans.push(Span::raw(" "));
            keycap::push_pill(
                spans,
                pills,
                format!(" {} ", name(current, true)),
                lit,
                None,
            );
        }
        let choices = presets
            .iter()
            .enumerate()
            .map(|(i, p)| (name(*p, *p == current), Button::Preset(i), *p == current));
        keycap::push_choices_lit(spans, pills, choices, lit, theme);
    } else {
        spans.push(Span::raw(" "));
        keycap::push_pill(
            spans,
            pills,
            format!(" {} ", name(current, true)),
            lit,
            cycle,
        );
        spans.push(Span::raw(" "));
    }
}

/// A window still on its way or refused, and the note on what is drawn.
/// A refused window says so: the footer carries the error, and "loading"
/// would be a promise the next poll may not keep.
fn push_window_state(
    spans: &mut Vec<Span<'static>>,
    app: &App,
    symbol: &str,
    drawn: Drawn,
    note: Option<&str>,
) {
    let theme = &app.theme;
    let loading = drawn.pending && (drawn.range, drawn.interval) != (app.range, app.interval);
    if loading {
        let window = format!("{} / {}", app.range.as_str(), app.interval.as_str());
        spans.push(if app.window_failed(symbol) {
            Span::styled(format!("{window} failed "), Style::new().fg(theme.error))
        } else {
            Span::styled(format!("loading {window} "), Style::new().fg(theme.accent))
        });
    }
    if let Some(note) = note {
        spans.push(Span::styled(format!("{note} "), theme.subtle()));
    }
}

/// The pre and post market switch behind its key, lit while on, with what
/// the extended sessions draw from (or why nothing). Intraday US equities
/// only: daily bars and other markets have no extended session.
fn push_ext(
    spans: &mut Vec<Span<'static>>,
    pills: &mut Pills,
    app: &App,
    symbol: &str,
    data: &TickerData,
    drawn: Drawn,
) {
    if drawn.interval == Interval::D1 || !market::is_us_equity(symbol) {
        return;
    }
    let theme = &app.theme;
    let loading = drawn.pending && (drawn.range, drawn.interval) != (app.range, app.interval);
    let failed = drawn.pending && app.window_failed(symbol);
    let mut feeds = Vec::new();
    let cut = visible_from(&data.candles, drawn.range);
    for c in &data.candles[cut..] {
        if market::window_at(c.ts).is_some_and(|w| w.session != market::Session::Open)
            && !feeds.contains(&c.feed)
        {
            feeds.push(c.feed);
        }
    }
    // Only the sessions switch pending shows here; a pending preset says
    // so on its own.
    let status = if drawn.pending && !loading {
        Some(if failed { "failed" } else { "loading" }.to_string())
    } else if !app.source_extended {
        // Not "no data", which reads as a gap the next poll may fill.
        Some("n/a".to_string())
    } else if drawn.sessions == Sessions::Regular {
        None
    } else if feeds.is_empty() {
        Some("no data".to_string())
    } else {
        let shown = feeds
            .iter()
            .map(|f| f.shown_label(app.hide_source))
            .filter(|label| !label.is_empty())
            .collect::<Vec<_>>()
            .join(" / ");
        (!shown.is_empty()).then_some(shown)
    };
    spans.push(Span::styled("· ", theme.faint()));
    let toggle = Some(Button::Key(Action::ToggleExtended));
    let key = app.keymap.labels(&[Action::ToggleExtended]);
    if !key.is_empty() {
        keycap::push_keycap(spans, pills, &key, toggle, theme);
    }
    let on = app.sessions == Sessions::Extended && app.source_extended;
    let style = keycap::on_style(theme, on);
    keycap::push_pill(spans, pills, " ext".to_string(), style, toggle);
    match status {
        Some(status) => spans.push(Span::styled(
            format!(" {status} "),
            Style::new().fg(theme.flat),
        )),
        None => spans.push(Span::raw(" ")),
    }
}

/// The chart's key: each kind of news mark on screen in the accent the
/// marks share (the shape is the story's sentiment, hollow when it is a
/// corporate event the ticker filed; the line chart draws every mark as a
/// dot), and the pre and post market shades when the window shows them.
/// Only what is on screen, so it stays a short line for a corner.
fn legend(marks: &[news_marks::Mark], symbol: &str, axis: &TimeAxis, app: &App) -> Line<'static> {
    let theme = &app.theme;
    let shapes: Vec<char> = marks
        .iter()
        .map(|m| news_marks::glyph(m.article, symbol, theme).0)
        .collect();
    let mut entries: Vec<(Span<'static>, &str)> = Vec::new();
    let mark = |c: char| Span::styled(c.to_string(), Style::new().fg(theme.accent));
    if app.chart_style == ChartStyle::Line {
        if !shapes.is_empty() {
            entries.push((mark('•'), "news"));
        }
    } else {
        for (shape, word) in [('▲', "bullish"), ('▼', "bearish"), ('◆', "neutral")] {
            if shapes.contains(&shape) {
                entries.push((mark(shape), word));
            }
        }
        if let Some(hollow) = ['△', '▽', '◇'].into_iter().find(|c| shapes.contains(c)) {
            entries.push((mark(hollow), "event"));
        }
    }
    if app.chart.session_shading {
        for (session, color, word) in [
            (market::Session::Pre, theme.pre_market_bg, "pre"),
            (market::Session::Post, theme.post_market_bg, "post"),
        ] {
            if axis.shades.iter().any(|(_, s)| *s == session) {
                entries.push((Span::styled("  ", Style::new().bg(color)), word));
            }
        }
    }
    if entries.is_empty() {
        return Line::default();
    }
    let mut spans = Vec::new();
    for (glyph, word) in entries {
        spans.push(Span::raw(" "));
        spans.push(glyph);
        spans.push(Span::styled(format!(" {word} "), theme.subtle()));
    }
    Line::from(spans)
}

/// The keys of the chart's own switches, each beside what it shows: the
/// style and the average type as their current value, the overlays and
/// panels as pills lit while on. A click works like the key.
fn toolbar(app: &App) -> Title {
    let theme = &app.theme;
    let items: [(Action, &str, Option<bool>); 6] = [
        (
            Action::ChartStyle,
            match app.chart_style {
                ChartStyle::Candles => "candles",
                ChartStyle::Line => "line",
            },
            None,
        ),
        (Action::ToggleSma, "MA", Some(app.show_sma)),
        (Action::MaType, app.ma_type.label(), None),
        (Action::ToggleRsi, "RSI", Some(app.show_rsi)),
        (Action::ToggleVolume, "vol", Some(app.show_volume)),
        (Action::NewsMarkers, "news", Some(app.show_news_markers)),
    ];
    let mut spans = Vec::new();
    let mut pills = Pills::new();
    for (action, label, on) in items {
        let key = app.keymap.labels(&[action]);
        if key.is_empty() {
            continue;
        }
        let button = Some(Button::Key(action));
        spans.push(Span::raw(" "));
        keycap::push_cap(&mut spans, &mut pills, &key, button, theme);
        let style = match on {
            Some(on) => keycap::on_style(theme, on),
            None => theme.subtle(),
        };
        keycap::push_pill(&mut spans, &mut pills, format!(" {label} "), style, button);
    }
    spans.push(Span::raw(" "));
    (Line::from(spans), pills)
}

fn push_title_span(spans: &mut Vec<Span<'static>>, span: Span<'static>, width: u16) {
    if spans.iter().map(Span::width).sum::<usize>() + span.width()
        <= width.saturating_sub(2) as usize
    {
        spans.push(span);
    }
}

/// The bar's clock is independent of the quote's clock in the rail. Keep
/// its price, provenance and timestamp together, including on mixed feeds.
/// `bar` is the newest one, or the bar of the `story` the chart went back to.
fn bar_line(data: &TickerData, bar: &Candle, story: bool, app: &App, width: u16) -> Line<'static> {
    let mut spans = Vec::new();
    if let Some(rule) = app.alerts.get(&data.quote.symbol) {
        spans.push(Span::styled(
            format!("alert {} {} · ", rule.level.label, rule.marker()),
            super::alerts::style(app, rule),
        ));
    }
    spans.extend([
        Span::styled(
            if story { "Story bar " } else { "Last bar " },
            app.theme.subtle(),
        ),
        Span::raw(fmt_price(bar.close)),
    ]);
    let us = market::is_us_equity(&data.quote.symbol);
    let time = format!(
        "{} {}",
        time_axis::label(bar.ts, "%d %b %H:%M", app.chart.timezone, us),
        time_axis::zone_name(app.chart.timezone, us),
    );
    for part in [bar.feed.shown_label(app.hide_source), time.as_str()] {
        if !part.is_empty() {
            let span = Span::styled(format!(" · {part}"), app.theme.subtle());
            if spans.iter().map(Span::width).sum::<usize>() + span.width() <= width as usize {
                spans.push(span);
            }
        }
    }
    Line::from(spans)
}

/// The chart's bottom border when the news marks have something to name:
/// the freshest of them, with its headline. Shared by both chart modes.
/// With an article in focus (the News card, the Split cursor) the border
/// names that one instead, or says why it has no bar, so the highlighted
/// mark never sits under somebody else's headline.
fn headline(
    marks: &[news_marks::Mark],
    focus: Option<Option<Spot>>,
    symbol: &str,
    width: u16,
    theme: &Theme,
) -> Option<Line<'static>> {
    let Some(spot) = focus else {
        return news_marks::headline(news_marks::latest(marks)?, symbol, width, theme);
    };
    match marks.iter().find(|m| m.focused) {
        Some(mark) => news_marks::headline(mark, symbol, width, theme),
        None => news_marks::no_bar(spot?, width, theme),
    }
}

// -- candle mode --------------------------------------------------------------

/// Column layout of the candle plot, handed to the volume panel below it so
/// every bar sits under the candle it belongs to.
struct CandleGeom {
    /// Width of the price-label gutter left of the plot.
    gutter: u16,
    plot_x: u16,
    body_w: u16,
    xs: Vec<u16>,
    sample_idx: Vec<usize>,
    axis: TimeAxis,
    /// The candles actually drawn: the newest of the window that fit.
    display: Vec<Candle>,
    /// Thin candles fill only the center column, and so do volume bars.
    thin: bool,
}

impl CandleGeom {
    /// Left column of candle `i`'s body.
    fn body_x(&self, i: usize) -> u16 {
        self.xs[i]
    }

    /// The columns a volume bar under candle `i` fills.
    fn bar_cols(&self, i: usize) -> std::ops::Range<u16> {
        if self.thin {
            let x = self.xs[i] + self.body_w / 2;
            x..x + 1
        } else {
            self.xs[i]..self.xs[i] + self.body_w
        }
    }
}

/// Hand-rolled candlestick renderer writing straight into the buffer at
/// half-block resolution: two subrows per terminal row, body `█ ▀ ▄`, wick
/// `│ ╵ ╷`, or with thin candles one column of strokes (`thin_column`).
/// ratatui's Chart widget has no candle graph type. Returns the
/// column layout for the volume panel, or None when the area was too small
/// to plot anything.
#[allow(clippy::too_many_arguments)]
fn render_price_candles(
    f: &mut Frame,
    area: Rect,
    app: &App,
    symbol: &str,
    data: &TickerData,
    drawn: Drawn,
    cut: usize,
    tools: bool,
    hits: &mut Vec<(Rect, Button)>,
) -> Option<CandleGeom> {
    let q = &data.quote;
    let draw_extended = drawn.sessions == Sessions::Extended && drawn.interval != Interval::D1;
    let extended_price = q.extended_price();
    let marker_is_bar = draw_extended && extended_price.is_none();
    let marker_price = if draw_extended {
        extended_price.unwrap_or_else(|| data.candles.last().map_or(q.price, |c| c.close))
    } else {
        q.price
    };
    let reference = if draw_extended && extended_price.is_some() {
        Some(q.extended_reference())
    } else {
        q.prev_close
    };
    let visible = &data.candles[cut..];
    // The ticker's story in focus and its bar. Read from the cache the News
    // and Split views fill, like every mark below, so this costs nothing.
    let focus = app
        .chart_focus(symbol)
        .filter(|_| app.show_news_markers)
        .and_then(|uid| {
            app.ticker_articles(symbol)
                .find(|a| a.original.uid == uid)
                .map(|a| {
                    let spot = news_marks::locate(a, &data.candles, drawn.interval, symbol);
                    (a, spot.map(|s| s.in_window(cut)))
                })
        });
    let story_bar = focus.and_then(|(_, spot)| spot?.bar());
    let panel = app.theme.panel();
    // Titles live on the border row, so the inner area is known before any
    // of them is: the block itself is rendered further down, once the
    // candle columns (and with them the candle size and the news marks)
    // are laid out.
    let inner = panel.inner(area);
    let show_quote = !super::rail::visible(app, f.area().height);

    // The gutter is sized on the whole window, so the layout stays put when
    // the bars on screen change; the axis itself follows those bars.
    let (lo, hi) = y_range(visible, reference, marker_price);
    let gutter = y_labels(lo, hi)
        .iter()
        .map(|s| s.chars().count())
        .max()
        .unwrap() as u16
        + 1;
    if inner.width <= gutter + 2 || inner.height <= 4 {
        let (title, pills) = chart_title(symbol, data, app, drawn, show_quote, area.width, None);
        hits.extend(keycap::place_left(pills, area));
        f.render_widget(panel.title(title), area);
        return None; // too small: leave the bare block
    }
    let plot = Rect {
        x: inner.x + gutter,
        y: inner.y + 1,
        width: inner.width - gutter,
        height: inner.height - 3, // bar context, time labels and date/timezone row
    };

    // Every candle gets a slot of body + 1 column of gap so neighbours never
    // fuse into a solid mass. A bar is its interval whatever the width: when
    // the window holds more bars than fit, the newest ones show and the
    // title counts the rest. The right margin stays out of the candle zone
    // entirely: it hosts the last-price marker.
    let mut margin = margin_cols(plot.width, app.chart.right_margin_pct);
    let fit = |margin: u16| (usize::from(plot.width - margin) / 2).max(1);
    let mut shown = newest_that_fit(visible.len(), fit(margin));
    // A story from before those bars takes the chart back to its own. There
    // is no live price in that window, so its margin goes to the candles.
    let back = story_bar.filter(|&at| at < shown.start);
    if let Some(at) = back {
        margin = 0;
        shown = window_on(visible.len(), fit(margin), at);
    }
    let usable = plot.width - margin;
    let max_cols = usable as usize;
    let display: Vec<Candle> = visible[shown.clone()].to_vec();
    let sample_idx: Vec<usize> = shown.clone().collect();
    // Nothing to count where every bar is on screen: without the margin the
    // way back to a story can be enough for all of them.
    let note = (display.len() < visible.len()).then(|| match back {
        Some(_) => format!(
            "bars {}-{} of {}",
            shown.start + 1,
            shown.end,
            visible.len()
        ),
        None => format!("last {} of {} bars", display.len(), visible.len()),
    });
    let (title, pills) = chart_title(
        symbol,
        data,
        app,
        drawn,
        show_quote,
        area.width,
        note.as_deref(),
    );
    hits.extend(keycap::place_left(pills, area));
    let title_w = title.width();
    let block = panel.title(title);
    // Today's price and yesterday's close say nothing about an older window,
    // and would flatten its candles.
    let (reference, scale_to) = match back {
        Some(_) => (None, display[0].close),
        None => (reference, marker_price),
    };
    let (y_lo, y_hi) = y_range(&display, reference, scale_to);
    let y_labels = y_labels(y_lo, y_hi);
    // Spread the visible history across the candle zone even when only
    // a few pre-market bars exist. Keep bodies at most 3 columns wide.
    let n = display.len();
    let thin = app.chart_style == ChartStyle::Candles && app.candle_body == CandleBody::Thin;
    let slot = (max_cols / n).clamp(1, 4) as u16;
    let body_w = slot.saturating_sub(1).max(1);
    let xs: Vec<u16> = (0..n)
        .map(|i| plot.x + (i * (usable - body_w) as usize / n.saturating_sub(1).max(1)) as u16)
        .collect();
    let axis = TimeAxis::build(
        &display,
        &xs.iter().map(|x| x + body_w / 2).collect::<Vec<_>>(),
        plot,
        drawn.interval,
        drawn.sessions,
        app.chart.timezone,
        market::is_us_equity(symbol),
        display.last().unwrap().ts,
    );

    // The ticker's news, placed on the candles on screen; rows older than
    // the first of them are dropped by `place`.
    let mut marks = if app.show_news_markers {
        news_marks::place(
            app.ticker_articles(symbol),
            &display,
            drawn.interval,
            focus.map(|(a, _)| a.original.uid.as_str()),
            symbol,
        )
    } else {
        Vec::new()
    };
    if let Some((a, Some(Spot::Next(at)))) = focus
        && shown.contains(&at)
    {
        news_marks::mark_next(&mut marks, at - shown.start, a);
    }
    let focus = focus.map(|(_, spot)| spot);
    // The switches go bottom right where they leave the headline its room;
    // a story beats the keys, which the footer also lists.
    let full = headline(&marks, focus, symbol, area.width, &app.theme);
    let tools = tools.then(|| toolbar(app)).and_then(|(line, pills)| {
        let room = area.width.saturating_sub(2 + line.width() as u16 + 1);
        let beside = headline(&marks, focus, symbol, room + 2, &app.theme);
        let fits = usize::from(area.width.saturating_sub(2)) > line.width();
        (fits && beside.is_some() == full.is_some()).then_some((line, pills, beside))
    });
    let block = match tools {
        Some((line, pills, beside)) => {
            let inner_right = area.right().saturating_sub(1);
            let x0 = inner_right.saturating_sub(line.width() as u16);
            hits.extend(keycap::place(pills, x0, area.bottom() - 1, inner_right));
            let block = block.title_bottom(line.right_aligned());
            match beside {
                Some(story) => block.title_bottom(story),
                None => block,
            }
        }
        None => match full {
            Some(line) => block.title_bottom(line),
            None => block,
        },
    };
    // The key to the marks and shades on screen, in the top right corner
    // inside the chart: the last bar's row leaves most of its width free.
    // On the border where that row is full, nowhere where both are.
    let legend = legend(&marks, symbol, &axis, app);
    let bar = &visible[back.unwrap_or(visible.len() - 1)];
    let bar = bar_line(data, bar, back.is_some(), app, inner.width);
    let row = Rect { height: 1, ..inner };
    let legend_w = legend.width() as u16;
    let beside_bar = legend_w > 0 && bar.width() as u16 + 1 + legend_w <= inner.width;
    let block = if legend_w > 0
        && !beside_bar
        && title_w + 1 + legend.width() <= usize::from(area.width.saturating_sub(2))
    {
        block.title(legend.clone().right_aligned())
    } else {
        block
    };
    f.render_widget(block, area);
    f.render_widget(bar, row);
    if beside_bar {
        let corner = Rect {
            x: row.right() - legend_w,
            width: legend_w,
            ..row
        };
        f.render_widget(legend, corner);
    }

    let buf = f.buffer_mut();
    axis.backdrop(
        buf,
        plot,
        &app.theme,
        app.chart.session_shading,
        true,
        app.chart.time_grid,
    );

    // Previous-close reference first; candles draw over it.
    if let Some(pc) = reference {
        let row = (scale(pc, y_lo, y_hi, plot.height as usize * 2) / 2) as u16;
        for x in (plot.x..plot.x + plot.width).step_by(2) {
            if let Some(cell) = buf.cell_mut((x, plot.y + row)) {
                cell.set_char('╌').set_fg(app.theme.ref_line);
            }
        }
    }

    // A level is context, not part of the scale: out-of-range rules keep
    // their exact label above the plot without flattening the candles.
    if let Some(rule) = app.alerts.get(symbol)
        && (y_lo..=y_hi).contains(&rule.level.price)
    {
        let row =
            plot.y + (scale(rule.level.price, y_lo, y_hi, plot.height as usize * 2) / 2) as u16;
        for x in (plot.x..plot.right()).step_by(2) {
            if let Some(cell) = buf.cell_mut((x, row)) {
                cell.set_char('╌')
                    .set_style(super::alerts::style(app, rule));
            }
        }
    }

    draw_prices(
        buf,
        plot,
        app,
        &display,
        (&xs, body_w),
        (y_lo, y_hi),
        dir_color(q, &app.theme),
    );

    // SMA overlay: connected braille lines threading between candles (bodies
    // win shared cells). Slow first so the fast line wins where they cross.
    // Computed over the full series; `sample_idx` entries index into
    // `visible`, hence the `cut` offset. Values pushed outside the visible
    // y-range by warm-up history break the line instead of pinning to the edge.
    if app.show_sma {
        let closes: Vec<f64> = data.candles.iter().map(|c| c.close).collect();
        let mut overlay = BrailleOverlay::new(plot.width, plot.height);
        for (period, color) in [
            (app.chart.sma_slow, app.theme.sma_slow),
            (app.chart.sma_fast, app.theme.sma_fast),
        ] {
            let line = indicators::ma(app.ma_type, &closes, period);
            let mut prev: Option<(i32, i32)> = None;
            for (i, &raw) in sample_idx.iter().enumerate() {
                let x = xs[i] + body_w / 2;
                let point = line[cut + raw]
                    .filter(|&v| (y_lo..=y_hi).contains(&v))
                    .map(|v| {
                        (
                            (x - plot.x) as i32 * 2,
                            scale(v, y_lo, y_hi, plot.height as usize * 4) as i32,
                        )
                    });
                match (prev, point) {
                    (Some(a), Some(b)) => overlay.line(a, b, color),
                    // A lone point (line break on either side) still shows.
                    (None, Some(b)) => overlay.dot(b.0, b.1, color),
                    _ => {}
                }
                prev = point;
            }
        }
        // Thin wicks are as easy to lose as they are to see: the averages
        // pass around them too.
        overlay.blit_with(buf, plot, |s| {
            is_candle_body(s) || (thin && matches!(s, "│" | "╵" | "╷"))
        });
    }

    // News marks: one glyph per candle that carried a story, sitting just
    // above its high, so the move and its reason share a column. Drawn
    // after the averages, which a mark may safely overwrite.
    for mark in &marks {
        let x = xs[mark.col] + body_w / 2;
        let top = (scale(display[mark.col].high, y_lo, y_hi, plot.height as usize * 2) / 2) as u16;
        let (ch, mut style) = news_marks::glyph(mark.article, symbol, &app.theme);
        if mark.focused {
            style = style
                .remove_modifier(Modifier::DIM)
                .add_modifier(Modifier::REVERSED | Modifier::BOLD);
        }
        let ch = if app.chart_style == ChartStyle::Line {
            '•'
        } else {
            ch
        };
        if let Some(cell) = buf.cell_mut((x, plot.y + top.saturating_sub(1))) {
            cell.set_char(ch).set_style(style);
        }
    }

    // Last-price marker in the right margin: a line at the quote's level
    // ending in the price tag, inverted in the tick's color while the
    // update pulse is active. With the margin off the title pulse remains.
    if margin > 0 {
        let row = plot.y + (scale(marker_price, y_lo, y_hi, plot.height as usize * 2) / 2) as u16;
        let color = if draw_extended && extended_price.is_some() {
            move_color(Some(marker_price - q.extended_reference()), &app.theme)
        } else {
            dir_color(q, &app.theme)
        };
        for x in plot.x + usable..plot.x + plot.width {
            if let Some(cell) = buf.cell_mut((x, row)) {
                cell.set_char('─').set_fg(color);
            }
        }
        let tag = fmt_price(marker_price);
        let len = tag.chars().count() as u16;
        if margin > len {
            let base = Style::new().fg(color).add_modifier(Modifier::BOLD);
            let style = if marker_is_bar {
                base
            } else {
                app.price_style(symbol, base)
            };
            buf.set_string(plot.x + plot.width - len, row, &tag, style);
            let label = if marker_is_bar {
                "bar"
            } else if draw_extended && extended_price.is_some() {
                match q
                    .timing
                    .extended
                    .and_then(market::window_at)
                    .map(|w| w.session)
                {
                    Some(market::Session::Pre) => "PRE",
                    Some(market::Session::Post) => "AH",
                    _ => "extended",
                }
            } else {
                "quote"
            };
            // The forming bar's time left rides along while the margin
            // has room: the candle the quote keeps redrawing, and when it
            // stops changing.
            let left = data
                .candles
                .last()
                .and_then(|c| bar_countdown(c, drawn.interval, symbol, app.now().timestamp()));
            let forms = match left {
                Some(left) => vec![format!("{label} {left}"), left, label.to_string()],
                None => vec![label.to_string()],
            };
            if let Some(text) = forms
                .iter()
                .find(|text| margin > text.chars().count() as u16)
            {
                let label_y = if row + 1 < plot.bottom() {
                    row + 1
                } else {
                    row - 1
                };
                buf.set_string(
                    plot.right() - text.chars().count() as u16,
                    label_y,
                    text,
                    app.theme.subtle(),
                );
            }
        }
    }

    // Price labels in the gutter; the shared adaptive time axis below.
    let dim = app.theme.subtle();
    let label_ys = [plot.y, plot.y + plot.height / 2, plot.y + plot.height - 1];
    for (label, y) in y_labels.iter().zip(label_ys) {
        let x = (plot.x - 1)
            .saturating_sub(label.chars().count() as u16)
            .max(inner.x);
        buf.set_string(x, y, label, dim);
    }
    axis.render(buf, plot, app.theme.subtle());

    Some(CandleGeom {
        gutter,
        plot_x: plot.x,
        body_w,
        xs,
        sample_idx,
        axis,
        display,
        thin,
    })
}

/// The same bars in the full chart and the compact chart around a Brief
/// event. Keep the line's color separate: a historical window can move in
/// the opposite direction to the live quote.
pub(super) fn draw_prices(
    buf: &mut ratatui::buffer::Buffer,
    plot: Rect,
    app: &App,
    display: &[Candle],
    (xs, body_w): (&[u16], u16),
    (y_lo, y_hi): (f64, f64),
    line_color: Color,
) {
    if app.chart_style == ChartStyle::Line {
        let mut line = BrailleOverlay::new(plot.width, plot.height);
        let mut previous = None;
        for (i, c) in display.iter().enumerate() {
            let point = (
                ((xs[i] + body_w / 2 - plot.x) * 2) as i32,
                scale(c.close, y_lo, y_hi, plot.height as usize * 4) as i32,
            );
            if let Some(prev) = previous {
                line.line(prev, point, line_color);
            } else {
                line.dot(point.0, point.1, line_color);
            }
            previous = Some(point);
        }
        line.blit(buf, plot);
    } else {
        let thin = app.candle_body == CandleBody::Thin;
        for (i, c) in display.iter().enumerate() {
            let prev_close = (i > 0).then(|| display[i - 1].close);
            let color = candle_color(c, prev_close, &app.theme);
            let body_x = xs[i];
            let wick_x = body_x + body_w / 2;
            if thin {
                for (row, ch) in thin_column(c, y_lo, y_hi, plot.height) {
                    if let Some(cell) = buf.cell_mut((wick_x, plot.y + row)) {
                        cell.set_char(ch).set_fg(color);
                    }
                }
                continue;
            }
            for (row, ch) in candle_column(c, y_lo, y_hi, plot.height) {
                for x in body_x..body_x + body_w {
                    // Wick glyphs only in the center column; the rest of the body
                    // width shows body halves alone.
                    let ch = if x == wick_x { ch } else { body_only(ch) };
                    if ch == ' ' {
                        continue;
                    }
                    if let Some(cell) = buf.cell_mut((x, plot.y + row)) {
                        cell.set_char(ch).set_fg(color);
                    }
                }
            }
        }
    }
}

/// Time left in the newest bar, `m:ss` (`h:mm:ss` from an hour up), while
/// `now` falls inside that bar's own interval: the bar the live quote keeps
/// redrawing. A US listing's bar ends with its session at the latest (the
/// last hour bar from 15:30 closes at 16:00). A last bar that `now` has
/// left behind (a delayed feed, a closed market) and daily bars get none.
fn bar_countdown(last: &Candle, interval: Interval, symbol: &str, now: i64) -> Option<String> {
    // Finnhub's candles are ticks stamped with their own time, not bars.
    if interval == Interval::D1 || last.feed == PriceFeed::Finnhub {
        return None;
    }
    let mut end = last.ts + interval.secs();
    if market::is_us_equity(symbol)
        && let Some(window) = market::window_at(last.ts)
    {
        end = end.min(window.end);
    }
    if !(last.ts..end).contains(&now) {
        return None;
    }
    let left = end - now;
    Some(if left >= 3_600 {
        format!("{}:{:02}:{:02}", left / 3_600, left % 3_600 / 60, left % 60)
    } else {
        format!("{}:{:02}", left / 60, left % 60)
    })
}

/// Price -> subrow index in `[0, sub_rows)`, 0 = top.
pub(super) fn scale(v: f64, y_lo: f64, y_hi: f64, sub_rows: usize) -> usize {
    (((y_hi - v) / (y_hi - y_lo) * sub_rows as f64) as usize).min(sub_rows - 1)
}

/// The bars a plot with room for `max` candles shows: the newest ones. Bars
/// are never merged into larger candles; a bar is its interval at every
/// width, and a narrow plot simply reaches less far back.
fn newest_that_fit(len: usize, max: usize) -> std::ops::Range<usize> {
    len.saturating_sub(max)..len
}

/// The bars a plot shows to have bar `at` among them. The window moves by
/// thirds of the plot rather than to every bar, so neighbouring stories
/// share one and the chart stands still between them. The bar is in the
/// middle third, or further left where the history starts, and what came
/// after it always has a third of the plot at least.
pub(super) fn window_on(len: usize, max: usize, at: usize) -> std::ops::Range<usize> {
    let third = (max / 3).max(1);
    let start = (at / third).saturating_sub(1) * third;
    // A plot of one bar shows that very bar.
    let start = start.max((at + 1).saturating_sub(max));
    let start = start.min(len.saturating_sub(max));
    start..(start + max).min(len)
}

/// Vertical span of the plot: the candles' lows and highs, the reference
/// line and the last-price marker (the quote can be fresher than the last
/// candle, and the marker must stay on screen), padded off the frame.
pub(super) fn y_range(candles: &[Candle], reference: Option<f64>, marker: f64) -> (f64, f64) {
    let (mut lo, mut hi) = candles
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), c| {
            (lo.min(c.low), hi.max(c.high))
        });
    if let Some(pc) = reference {
        lo = lo.min(pc);
        hi = hi.max(pc);
    }
    lo = lo.min(marker);
    hi = hi.max(marker);
    let pad = ((hi - lo) * 0.05).max(hi.abs() * 0.0005).max(1e-9);
    (lo - pad, hi + pad)
}

/// Top, middle and bottom price labels of the gutter.
fn y_labels(y_lo: f64, y_hi: f64) -> [String; 3] {
    [
        fmt_price(y_hi),
        fmt_price((y_lo + y_hi) / 2.0),
        fmt_price(y_lo),
    ]
}

// -- braille overlay ----------------------------------------------------------

/// Unicode braille bit for the dot at (dx in 0..2, dy in 0..4) of a cell.
const BRAILLE_BITS: [[u8; 2]; 4] = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];

/// Braille canvas over the candle plot, 2x4 dots per terminal cell. The SMA
/// overlay draws its segments here and `blit` merges the result into the
/// frame, with candle bodies keeping their cells.
pub(crate) struct BrailleOverlay {
    cols: u16,
    rows: u16,
    /// Per cell: accumulated dot mask + the color of the last line to touch
    /// it (so the fast SMA wins where the two cross, like the old dots did).
    cells: Vec<(u8, Color)>,
}

impl BrailleOverlay {
    pub(crate) fn new(cols: u16, rows: u16) -> Self {
        Self {
            cols,
            rows,
            cells: vec![(0, Color::Reset); cols as usize * rows as usize],
        }
    }

    /// Set one dot in dot coordinates (x in 0..cols*2, y in 0..rows*4);
    /// out-of-range dots are dropped, not clamped.
    pub(crate) fn dot(&mut self, x: i32, y: i32, color: Color) {
        if x < 0 || y < 0 {
            return;
        }
        let (cx, cy) = (x as u16 / 2, y as u16 / 4);
        if cx >= self.cols || cy >= self.rows {
            return;
        }
        let cell = &mut self.cells[cy as usize * self.cols as usize + cx as usize];
        cell.0 |= BRAILLE_BITS[y as usize % 4][x as usize % 2];
        cell.1 = color;
    }

    /// Straight segment between two dots (integer Bresenham).
    pub(crate) fn line(&mut self, (x0, y0): (i32, i32), (x1, y1): (i32, i32), color: Color) {
        let (dx, dy) = ((x1 - x0).abs(), -(y1 - y0).abs());
        let (sx, sy) = (if x0 < x1 { 1 } else { -1 }, if y0 < y1 { 1 } else { -1 });
        let (mut x, mut y, mut err) = (x0, y0, dx + dy);
        loop {
            self.dot(x, y, color);
            if x == x1 && y == y1 {
                return;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x += sx;
            }
            if e2 <= dx {
                err += dx;
                y += sy;
            }
        }
    }

    /// Merge into the frame at `plot`. Candle bodies keep their cells; wicks
    /// and the prev-close dashes give way, exactly like the old per-column
    /// dots did.
    pub(crate) fn blit(&self, buf: &mut ratatui::buffer::Buffer, plot: Rect) {
        self.blit_with(buf, plot, is_candle_body);
    }

    /// `blit`, leaving alone every cell whose glyph `keep` accepts.
    fn blit_with(
        &self,
        buf: &mut ratatui::buffer::Buffer,
        plot: Rect,
        keep: impl Fn(&str) -> bool,
    ) {
        for cy in 0..self.rows {
            for cx in 0..self.cols {
                let (mask, color) = self.cells[cy as usize * self.cols as usize + cx as usize];
                if mask == 0 {
                    continue;
                }
                let Some(cell) = buf.cell_mut((plot.x + cx, plot.y + cy)) else {
                    continue;
                };
                if keep(cell.symbol()) {
                    continue;
                }
                let ch = char::from_u32(0x2800 + mask as u32).unwrap_or('·');
                cell.set_char(ch).set_fg(color);
            }
        }
    }
}

/// Body glyphs of both candle widths: averages never draw over a body.
fn is_candle_body(symbol: &str) -> bool {
    matches!(symbol, "█" | "▀" | "▄" | "┃" | "╿" | "╽" | "╹" | "╻")
}

#[derive(Clone, Copy, PartialEq)]
enum Half {
    Body,
    Wick,
    Empty,
}

/// The thin candle: one column of box-drawing strokes on the same half-cell
/// grid as `candle_column`, a heavy body and a light wick. Unlike half
/// blocks, a cell may hold both, so a wick ending in the cell where the
/// body ends stays visible (`╿` `╽`), centered under the wick above it.
fn thin_column(c: &Candle, y_lo: f64, y_hi: f64, rows: u16) -> Vec<(u16, char)> {
    let half = halves(c, y_lo, y_hi, rows);
    (0..rows)
        .filter_map(|row| {
            let ch = match (half(row as usize * 2), half(row as usize * 2 + 1)) {
                (Half::Body, Half::Body) => '┃',
                (Half::Body, Half::Wick) => '╿',
                (Half::Wick, Half::Body) => '╽',
                (Half::Body, Half::Empty) => '╹',
                (Half::Empty, Half::Body) => '╻',
                (Half::Wick, Half::Wick) => '│',
                (Half::Wick, Half::Empty) => '╵',
                (Half::Empty, Half::Wick) => '╷',
                (Half::Empty, Half::Empty) => return None,
            };
            Some((row, ch))
        })
        .collect()
}

/// What each half-cell of a candle's column holds. The body spans
/// [scale(max(o,c)), scale(min(o,c))] inclusive, so a doji still occupies
/// one subrow and every candle stays visible.
fn halves(c: &Candle, y_lo: f64, y_hi: f64, rows: u16) -> impl Fn(usize) -> Half {
    let sub_rows = rows as usize * 2;
    let body_top = scale(c.open.max(c.close), y_lo, y_hi, sub_rows);
    let body_bot = scale(c.open.min(c.close), y_lo, y_hi, sub_rows);
    let wick_top = scale(c.high, y_lo, y_hi, sub_rows);
    let wick_bot = scale(c.low, y_lo, y_hi, sub_rows);
    move |sub: usize| {
        if (body_top..=body_bot).contains(&sub) {
            Half::Body
        } else if (wick_top..=wick_bot).contains(&sub) {
            Half::Wick
        } else {
            Half::Empty
        }
    }
}

/// The glyphs of one candle's wick column, as (row offset, char) pairs.
/// Each terminal row covers subrows 2r and 2r+1; where the body and a wick
/// share a cell, the body half wins.
fn candle_column(c: &Candle, y_lo: f64, y_hi: f64, rows: u16) -> Vec<(u16, char)> {
    let half = halves(c, y_lo, y_hi, rows);
    (0..rows)
        .filter_map(|row| {
            let ch = match (half(row as usize * 2), half(row as usize * 2 + 1)) {
                (Half::Body, Half::Body) => '█',
                (Half::Body, _) => '▀',
                (_, Half::Body) => '▄',
                (Half::Wick, Half::Wick) => '│',
                (Half::Wick, Half::Empty) => '╵',
                (Half::Empty, Half::Wick) => '╷',
                (Half::Empty, Half::Empty) => return None,
            };
            Some((row, ch))
        })
        .collect()
}

/// Body columns beside the wick column keep only the body halves.
fn body_only(ch: char) -> char {
    match ch {
        '█' | '▀' | '▄' => ch,
        _ => ' ',
    }
}

/// Finnhub synthesizes flat o=h=l=c candles, so a doji falls back to the
/// direction against the previous candle's close.
fn candle_color(c: &Candle, prev_close: Option<f64>, theme: &Theme) -> Color {
    if c.close > c.open {
        theme.up
    } else if c.close < c.open {
        theme.down
    } else {
        match prev_close {
            Some(p) if c.close < p => theme.down,
            Some(_) => theme.up,
            None => theme.flat,
        }
    }
}

// -- volume panel -------------------------------------------------------------

/// IEX is one exchange, a few percent of the tape. Its share counts survive
/// only on charts without consolidated bars (`extended::apply` swaps them
/// out otherwise), and then the panel names the venue rather than passing
/// them off as the market's volume.
fn single_venue_volume(candles: &[Candle]) -> bool {
    let mut feeds = candles
        .iter()
        .filter(|c| c.volume.is_some())
        .map(|c| c.feed);
    feeds.next() == Some(PriceFeed::Iex) && feeds.all(|f| f == PriceFeed::Iex)
}

fn volume_title(last: Option<f64>, single_venue: bool, theme: &Theme) -> Line<'static> {
    let mut spans = vec![Span::styled(
        " Vol ",
        Style::new().fg(theme.accent).add_modifier(Modifier::BOLD),
    )];
    if let Some(v) = last {
        spans.push(Span::styled(
            format!("{} ", fmt_volume(v)),
            Style::new().fg(theme.flat),
        ));
    }
    if single_venue {
        spans.push(Span::styled("IEX only ", Style::new().fg(theme.flat)));
    }
    Line::from(spans)
}

/// Lower block glyphs by eighths: four panel rows resolve 32 bar heights,
/// enough to tell a regular session from a quiet premarket next to an
/// auction print.
const LOWER_EIGHTHS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

/// Volume bars sharing the candles' columns exactly: same gutter, same
/// slots, and the right margin left empty (the last-price marker lives
/// there, a bar under it would read as one more candle). Each bar takes its
/// candle's color, so the panel shows which side the volume was on.
fn render_volume_candles(
    f: &mut Frame,
    area: Rect,
    geom: &CandleGeom,
    single_venue: bool,
    chart: &ChartDefaults,
    theme: &Theme,
) {
    let vmax = geom
        .display
        .iter()
        .filter_map(|c| c.volume)
        .fold(0.0, f64::max);
    // The newest bars can lack a count while the delayed consolidated feed
    // catches up; the title keeps the latest one known.
    let last = geom.display.iter().rev().find_map(|c| c.volume);
    let block = theme.panel().title(volume_title(last, single_venue, theme));
    let inner = block.inner(area);
    f.render_widget(block, area);
    if vmax <= 0.0 || inner.height == 0 || inner.width <= geom.gutter {
        return;
    }

    let buf = f.buffer_mut();
    let plot = Rect::new(
        geom.plot_x,
        inner.y,
        inner.right().saturating_sub(geom.plot_x),
        inner.height,
    );
    geom.axis.backdrop(
        buf,
        plot,
        theme,
        chart.session_shading,
        false,
        chart.time_grid,
    );
    let levels = inner.height as usize * LOWER_EIGHTHS.len();
    for (i, c) in geom.display.iter().enumerate() {
        let Some(v) = c.volume else { continue };
        // Eighths filled from the bottom up. A traded candle keeps at least a
        // stub so a quiet session still reads as data, not as a gap.
        let filled = (((v / vmax) * levels as f64).round() as usize).clamp(1, levels);
        let color = candle_color(c, (i > 0).then(|| geom.display[i - 1].close), theme);
        for row in 0..inner.height {
            let lower = (inner.height - 1 - row) as usize * LOWER_EIGHTHS.len();
            let ch = match filled.saturating_sub(lower).min(LOWER_EIGHTHS.len()) {
                0 => continue,
                n => LOWER_EIGHTHS[n - 1],
            };
            for x in geom.bar_cols(i) {
                if let Some(cell) = buf.cell_mut((x, inner.y + row)) {
                    cell.set_char(ch).set_fg(color);
                }
            }
        }
    }

    // Peak right-aligned in the price chart's gutter, like its own labels.
    let label = fmt_volume(vmax);
    let len = label.chars().count() as u16;
    if len < geom.gutter {
        buf.set_string(geom.plot_x - 1 - len, inner.y, &label, theme.subtle());
    }
}

// -- RSI panel ----------------------------------------------------------------

fn render_rsi(
    f: &mut Frame,
    area: Rect,
    data: &TickerData,
    cut: usize,
    geom: &CandleGeom,
    chart: &ChartDefaults,
    theme: &Theme,
) {
    let period = chart.rsi_period;
    let closes: Vec<f64> = data.candles.iter().map(|c| c.close).collect();
    let values = indicators::rsi(&closes, period);
    let Some(last) = values.last().copied().flatten() else {
        f.render_widget(
            Paragraph::new(
                Line::from(format!("not enough history for RSI({period})")).style(theme.subtle()),
            )
            .block(theme.panel_titled(format!(" RSI({period}) "))),
            area,
        );
        return;
    };
    // The figure is the one at the right edge, also where a story took the
    // chart back from the newest bars.
    let edge = geom.sample_idx.last().and_then(|raw| values[cut + raw]);
    let last = edge.unwrap_or(last);
    let color = if last >= 70.0 {
        theme.down
    } else if last <= 30.0 {
        theme.up
    } else {
        theme.flat
    };
    let block = theme.panel().title(Line::from(vec![
        Span::styled(
            format!(" RSI({period}) "),
            Style::new().fg(theme.accent).add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!("{last:.1} "), Style::new().fg(color)),
    ]));
    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.height == 0 || inner.right() <= geom.plot_x {
        return;
    }
    let plot = Rect::new(
        geom.plot_x,
        inner.y,
        inner.right() - geom.plot_x,
        inner.height,
    );
    let buf = f.buffer_mut();
    geom.axis.backdrop(
        buf,
        plot,
        theme,
        chart.session_shading,
        false,
        chart.time_grid,
    );
    for value in [30.0, 70.0] {
        let y = plot.y + (scale(value, 0.0, 100.0, plot.height as usize * 2) / 2) as u16;
        for x in (plot.x..plot.right()).step_by(2) {
            if let Some(cell) = buf.cell_mut((x, y)) {
                cell.set_char('╌').set_fg(theme.ref_line);
            }
        }
    }
    for value in [0.0, 50.0, 100.0] {
        let y = plot.y + (scale(value, 0.0, 100.0, plot.height as usize * 2) / 2) as u16;
        let text = format!("{value:.0}");
        buf.set_string(plot.x - 1 - text.len() as u16, y, text, theme.subtle());
    }
    let mut line = BrailleOverlay::new(plot.width, plot.height);
    let mut prev = None;
    for (i, raw) in geom.sample_idx.iter().enumerate() {
        let point = values[cut + raw].map(|v| {
            (
                ((geom.body_x(i) + geom.body_w / 2 - plot.x) * 2) as i32,
                scale(v, 0.0, 100.0, plot.height as usize * 4) as i32,
            )
        });
        match (prev, point) {
            (Some(a), Some(b)) => line.line(a, b, theme.rsi_line),
            (None, Some(b)) => line.dot(b.0, b.1, theme.rsi_line),
            _ => {}
        }
        prev = point;
    }
    line.blit(buf, plot);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_narrow_plot_shows_the_newest_bars_and_never_merges() {
        assert_eq!(newest_that_fit(192, 70), 122..192);
        assert_eq!(newest_that_fit(30, 70), 0..30);
        assert_eq!(newest_that_fit(0, 70), 0..0);
    }

    #[test]
    fn the_window_of_a_story_holds_its_bar_and_what_came_after() {
        for len in 1..90 {
            for max in 1..40 {
                let mut windows = std::collections::HashSet::new();
                for at in 0..len {
                    let shown = window_on(len, max, at);
                    assert!(shown.contains(&at), "{at} of {len} in {max}: {shown:?}");
                    assert_eq!(shown.len(), max.min(len));
                    let after = shown.end - 1 - at;
                    assert!(
                        shown.end == len || after + 1 >= max / 3,
                        "{at} of {len} in {max}: {shown:?}"
                    );
                    windows.insert(shown.start);
                }
                // By thirds, not by bars.
                assert!(windows.len() <= len / (max / 3).max(1) + 2);
            }
        }
    }

    #[test]
    fn volume_names_a_single_venue_only_when_nothing_else_counts() {
        let bar = |feed, volume| Candle {
            feed,
            volume,
            ..Default::default()
        };
        let iex = bar(PriceFeed::Iex, Some(10.0));
        let sip = bar(PriceFeed::DelayedSip, Some(900.0));
        assert!(single_venue_volume(&[iex, iex]));
        assert!(!single_venue_volume(&[iex, sip]));
        assert!(!single_venue_volume(&[sip]));
        assert!(!single_venue_volume(&[bar(PriceFeed::Iex, None)]));
        assert!(single_venue_volume(&[
            bar(PriceFeed::DelayedSip, None),
            iex
        ]));
    }

    fn candle(open: f64, high: f64, low: f64, close: f64) -> Candle {
        Candle {
            feed: Default::default(),
            ts: 0,
            open,
            high,
            low,
            close,
            volume: None,
        }
    }

    /// RSI reserves first, so its threshold is exactly where it always was
    /// (height 20), and volume only takes rows the price chart can spare.
    #[test]
    fn panel_split_feeds_the_price_chart_first() {
        assert_eq!(
            panel_split(40, true, true),
            (VOLUME_PANEL_HEIGHT, RSI_PANEL_HEIGHT)
        );
        assert_eq!(panel_split(20, true, true), (0, RSI_PANEL_HEIGHT));
        // One row short of RSI, but the cheaper volume panel still fits.
        assert_eq!(panel_split(19, true, true), (VOLUME_PANEL_HEIGHT, 0));
        assert_eq!(panel_split(17, true, true), (0, 0));
        assert_eq!(panel_split(20, true, false), (VOLUME_PANEL_HEIGHT, 0));
        // Toggled off panels never reserve anything.
        assert_eq!(panel_split(40, false, false), (0, 0));
        assert_eq!(panel_split(40, false, true), (0, RSI_PANEL_HEIGHT));
    }

    fn flat_series(n: usize, step_secs: i64) -> Vec<Candle> {
        (0..n)
            .map(|i| {
                let mut c = candle(1.0, 1.0, 1.0, 1.0);
                c.ts = i as i64 * step_secs;
                c
            })
            .collect()
    }

    #[test]
    fn visible_from_trims_to_the_trailing_range() {
        // 3 days of gapless 5m candles, 1d window: only the last day shows.
        let candles = flat_series(3 * 288, 300);
        assert_eq!(visible_from(&candles, Range::D1), 2 * 288);
        // Everything fits into the window: nothing to trim.
        assert_eq!(visible_from(&candles[..10], Range::D1), 0);
        assert_eq!(visible_from(&[], Range::D1), 0);
    }

    #[test]
    fn visible_from_keeps_a_drawable_pair() {
        // Candles sparser than the window (10 days apart, 1d range): the
        // window alone would leave a single candle.
        let candles = flat_series(5, 10 * 86_400);
        assert_eq!(visible_from(&candles, Range::D1), 3);
    }

    #[test]
    fn margin_cols_scales_and_keeps_a_candle_zone() {
        assert_eq!(margin_cols(100, 20), 20);
        assert_eq!(margin_cols(100, 0), 0);
        assert_eq!(margin_cols(10, 50), 5);
        // Tiny plots always keep at least 2 drawable columns.
        assert_eq!(margin_cols(3, 50), 1);
    }

    #[test]
    fn candle_column_worked_example() {
        let cols = candle_column(&candle(2.0, 9.0, 1.0, 6.0), 0.0, 10.0, 5);
        assert_eq!(cols, vec![(0, '╷'), (1, '│'), (2, '█'), (3, '█'), (4, '▀')]);
    }

    #[test]
    fn countdown_runs_inside_the_newest_bar_only() {
        // Tue 2026-11-24 15:00 ET = 20:00 UTC (EST), a regular session.
        let bar = Candle {
            ts: 1_795_550_400,
            ..candle(1.0, 1.0, 1.0, 1.0)
        };
        let at = |secs: i64| bar.ts + secs;
        assert_eq!(
            bar_countdown(&bar, Interval::M5, "AAPL", at(0)).as_deref(),
            Some("5:00")
        );
        assert_eq!(
            bar_countdown(&bar, Interval::M5, "AAPL", at(139)).as_deref(),
            Some("2:41")
        );
        assert_eq!(bar_countdown(&bar, Interval::M5, "AAPL", at(300)), None);
        assert_eq!(bar_countdown(&bar, Interval::M5, "AAPL", at(-1)), None);
        assert_eq!(bar_countdown(&bar, Interval::D1, "AAPL", at(10)), None);
        // The 15:30 hour bar closes with the session at 16:00, not 16:30.
        let late = Candle {
            ts: bar.ts + 1_800,
            ..bar
        };
        assert_eq!(
            bar_countdown(&late, Interval::M60, "AAPL", late.ts + 60).as_deref(),
            Some("29:00")
        );
        // Finnhub's tick candles carry the tick's time, not a bar's start.
        let tick = Candle {
            feed: PriceFeed::Finnhub,
            ..bar
        };
        assert_eq!(bar_countdown(&tick, Interval::M5, "AAPL", at(10)), None);
        // Crypto has no session to end the bar early.
        assert_eq!(
            bar_countdown(&late, Interval::M60, "BTC-USD", late.ts + 60).as_deref(),
            Some("59:00")
        );
    }

    /// The thick worked example, thin: the body's last cell keeps the wick
    /// below it (`╿`) where the half block shows the body alone (`▀`).
    #[test]
    fn thin_column_worked_example() {
        let c = candle(2.0, 9.0, 1.0, 6.0);
        assert_eq!(
            thin_column(&c, 0.0, 10.0, 5),
            vec![(0, '╷'), (1, '│'), (2, '┃'), (3, '┃'), (4, '╿')]
        );
        assert_eq!(candle_column(&c, 0.0, 10.0, 5)[4], (4, '▀'));
        // A body starting in a lower half under a wick, ending in an upper
        // half with nothing below it.
        assert_eq!(
            thin_column(&candle(4.0, 7.5, 4.0, 6.5), 0.0, 10.0, 5),
            vec![(1, '╽'), (2, '┃'), (3, '╹')]
        );
        let doji = thin_column(&candle(5.0, 5.0, 5.0, 5.0), 0.0, 10.0, 5);
        assert_eq!(doji.len(), 1);
        assert!(matches!(doji[0].1, '╹' | '╻'));
    }

    /// Averages draw around every candle body. Thin wicks are kept on
    /// request; the thick chart still lets an average cross a wick.
    #[test]
    fn averages_keep_off_candle_bodies_and_thin_wicks() {
        let plot = Rect::new(0, 0, 4, 1);
        let mut overlay = BrailleOverlay::new(4, 1);
        for x in 0..8 {
            overlay.dot(x, 1, Color::Red);
        }
        let base = |glyphs: [&str; 4]| {
            let mut buf = ratatui::buffer::Buffer::empty(plot);
            for (x, g) in glyphs.iter().enumerate() {
                buf[(x as u16, 0)].set_symbol(g);
            }
            buf
        };
        let row = |buf: &ratatui::buffer::Buffer| {
            (0..4)
                .map(|x| buf[(x, 0)].symbol().to_string())
                .collect::<String>()
        };
        let mut thick = base(["█", "┃", "│", " "]);
        overlay.blit(&mut thick, plot);
        assert!(row(&thick).starts_with("█┃"));
        assert!(!row(&thick).contains('│'), "{}", row(&thick));
        let mut thin = base(["█", "┃", "│", " "]);
        overlay.blit_with(&mut thin, plot, |s| {
            is_candle_body(s) || matches!(s, "│" | "╵" | "╷")
        });
        assert!(row(&thin).starts_with("█┃│"), "{}", row(&thin));
    }

    #[test]
    fn doji_is_always_visible() {
        let cols = candle_column(&candle(5.0, 5.0, 5.0, 5.0), 0.0, 10.0, 5);
        assert_eq!(cols.len(), 1);
        assert!(matches!(cols[0].1, '▀' | '▄'));
    }

    #[test]
    fn braille_overlay_draws_lines_and_yields_to_bodies() {
        use ratatui::buffer::Buffer;

        // A horizontal segment across the top dot row of a 2x1 plot: both
        // cells get the two upper dots (0x01 | 0x08 = '⠉').
        let mut o = BrailleOverlay::new(2, 1);
        o.line((0, 0), (3, 0), Color::Red);
        let plot = Rect::new(0, 0, 2, 1);
        let mut buf = Buffer::empty(plot);
        buf.cell_mut((0, 0)).unwrap().set_char('█'); // candle body
        o.blit(&mut buf, plot);
        assert_eq!(
            buf.cell((0, 0)).unwrap().symbol(),
            "█",
            "body lost its cell"
        );
        assert_eq!(buf.cell((1, 0)).unwrap().symbol(), "⠉");
        assert_eq!(buf.cell((1, 0)).unwrap().fg, Color::Red);

        // Where two lines share a cell the later one wins the color but the
        // earlier dots stay merged into the glyph.
        let mut o = BrailleOverlay::new(1, 1);
        o.dot(0, 0, Color::Red);
        o.dot(0, 3, Color::Blue);
        let plot = Rect::new(0, 0, 1, 1);
        let mut buf = Buffer::empty(plot);
        o.blit(&mut buf, plot);
        let cell = buf.cell((0, 0)).unwrap();
        assert_eq!(cell.symbol(), "⡁"); // 0x01 | 0x40
        assert_eq!(cell.fg, Color::Blue);

        // Out-of-range dots are dropped, never wrapped onto other cells.
        let mut o = BrailleOverlay::new(1, 1);
        o.dot(-1, 0, Color::Red);
        o.dot(2, 5, Color::Red);
        assert!(o.cells.iter().all(|&(mask, _)| mask == 0));
    }

    #[test]
    fn candle_colors() {
        let t = Theme::default();
        assert_eq!(candle_color(&candle(1.0, 2.0, 1.0, 2.0), None, &t), t.up);
        assert_eq!(candle_color(&candle(2.0, 2.0, 1.0, 1.0), None, &t), t.down);
        // Doji: direction against the previous close, flat without one.
        let doji = candle(5.0, 5.0, 5.0, 5.0);
        assert_eq!(candle_color(&doji, Some(6.0), &t), t.down);
        assert_eq!(candle_color(&doji, Some(4.0), &t), t.up);
        assert_eq!(candle_color(&doji, None, &t), t.flat);
    }
}
