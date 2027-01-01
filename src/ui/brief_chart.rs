//! The bar around a Brief event, from the history already on hand for its
//! watchlist ticker. Neither the global cursor nor the live quote drives it.

use chrono::{DateTime, Utc};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::app::{App, ChartStyle};
use crate::domain::{Candle, Interval, Sessions, fmt_price};
use crate::market;
use crate::ui::chart;
use crate::ui::news_marks::{self, Spot};
use crate::ui::time_axis::{self, TimeAxis};

pub(super) fn render(f: &mut Frame, area: Rect, app: &App, ticker: &str, published: DateTime<Utc>) {
    let theme = &app.theme;
    let panel = theme.panel();
    let inner = panel.inner(area);
    let muted = theme.subtle();
    let accent = Style::new().fg(theme.accent).bold();
    let mut title = Line::styled(format!(" {ticker} "), accent);
    let data = app.data.get(ticker);
    let Some(data) = data.filter(|d| !d.candles.is_empty()) else {
        let msg = if app.errors.contains_key(ticker) || !app.is_polled(ticker) {
            "Price history unavailable"
        } else if data.is_some() {
            "No bars in this window"
        } else {
            "Loading price history…"
        };
        f.render_widget(
            Paragraph::new(Line::styled(msg, muted)).block(panel.title(title)),
            area,
        );
        return;
    };

    let ((range, interval, sessions), pending) = app.chart_window(ticker);
    let cut = chart::visible_from(&data.candles, range);
    let bars = &data.candles[cut..];
    let spot = news_marks::locate_at(published.timestamp(), &data.candles, interval, ticker)
        .unwrap()
        .in_window(cut);
    let bar = &bars[spot.bar().unwrap_or(bars.len() - 1)];
    title.push_span(Span::styled(format!("{} ", interval.as_str()), muted));
    if app.from_cache.contains_key(ticker) {
        title.push_span(Span::styled("cached ", muted));
    } else if app.window_failed(ticker) {
        title.push_span(Span::styled("update failed ", muted));
    } else if pending {
        title.push_span(Span::styled("updating ", muted));
    }

    let zone = app.chart.timezone;
    let us = market::is_us_equity(ticker);
    let fmt = if interval == Interval::D1 {
        "%d %b"
    } else {
        "%d %b %H:%M"
    };
    let clock = Line::styled(
        format!(
            " {}{} {} ",
            if spot.bar().is_some() { "" } else { "last " },
            time_axis::label(bar.ts, fmt, zone, us),
            time_axis::zone_name(zone, us)
        ),
        muted,
    );
    let room = usize::from(inner.width);
    let mut panel = if title.width() + clock.width() < room {
        panel.title(clock.right_aligned())
    } else {
        panel
    }
    .title(title);

    if let Some(note) = news_marks::no_bar(spot, area.width, theme) {
        panel = panel.title_bottom(note);
    } else if spot.bar().is_some() {
        // Some daily bars are stamped at midnight. The first trade is
        // still at the opening bell, after a premarket publication.
        let before_open = interval == Interval::D1
            && bar
                .trading_bounds(ticker, interval)
                .is_some_and(|(session, _)| published.timestamp() < session.start);
        let which = if before_open || matches!(spot, Spot::Next(_)) {
            "Next bar"
        } else {
            "Story bar"
        };
        let price = if app.now().timestamp() < news_marks::end(bar, interval, ticker) {
            "last"
        } else {
            "close"
        };
        let mut line = Line::styled(format!(" {which} · {price} "), muted);
        let value = Span::styled(
            format!("{} ", fmt_price(bar.close)),
            Style::new().fg(theme.text).bold(),
        );
        if line.width() + value.width() > room {
            line = Line::styled(format!(" {which} "), muted);
        }
        if line.width() + value.width() <= room {
            line.push_span(value);
            for s in [
                data.quote.currency.as_deref().unwrap_or_default(),
                bar.feed.shown_label(app.hide_source),
            ] {
                let part = Span::styled(format!("{s} "), muted);
                if !s.is_empty() && line.width() + part.width() <= room {
                    line.push_span(part);
                }
            }
        }
        panel = panel.title_bottom(line);
    }
    f.render_widget(panel, area);
    if inner.width >= 8 && inner.height >= 3 {
        draw_bars(f, inner, app, bars, (interval, sessions), us, spot);
    }
}

fn draw_bars(
    f: &mut Frame,
    inner: Rect,
    app: &App,
    bars: &[Candle],
    (interval, sessions): (Interval, Sessions),
    us: bool,
    spot: Spot,
) {
    let theme = &app.theme;
    let muted = theme.subtle();
    let index = spot.bar().unwrap_or(bars.len() - 1);
    let bar = &bars[index];
    // One column per bar plus a gap, never re-bucket to fit. Reserve the
    // top row for a mark even when the selected bar is the highest one.
    let gutter = if inner.width >= 24 { 9 } else { 0 };
    let axis_rows = if inner.height >= 7 && bars.len() > 1 {
        2
    } else {
        0
    };
    let plot = Rect::new(
        inner.x + gutter,
        inner.y + 1,
        inner.width - gutter,
        inner.height - axis_rows - 1,
    );
    let shown = chart::window_on(bars.len(), usize::from(plot.width / 2), index);
    let selected = index - shown.start;
    let display = &bars[shown];
    let xs: Vec<_> = (0..display.len())
        .map(|i| {
            plot.x
                + if display.len() == 1 {
                    plot.width / 2
                } else {
                    (i * usize::from(plot.width - 1) / (display.len() - 1)) as u16
                }
        })
        .collect();
    let last = display.last().unwrap();
    let (lo, hi) = chart::y_range(display, None, bar.close);
    let buf = f.buffer_mut();
    if display.len() > 1 {
        let axis = TimeAxis::build(
            display,
            &xs,
            plot,
            interval,
            sessions,
            app.chart.timezone,
            us,
            last.ts,
        );
        axis.backdrop(
            buf,
            plot,
            theme,
            app.chart.session_shading,
            false,
            app.chart.time_grid,
        );
        if axis_rows > 0 {
            axis.render(buf, plot, muted);
        }
    }
    if gutter > 0 {
        for (price, y) in [(hi, plot.y), (lo, plot.bottom() - 1)] {
            let label = fmt_price(price);
            if label.len() < usize::from(gutter) {
                buf.set_string(plot.x - 1 - label.len() as u16, y, label, muted);
            }
        }
    }
    let color = chart::move_color(Some(last.close - display[0].close), theme);
    chart::draw_prices(buf, plot, app, display, (&xs, 1), (lo, hi), color);

    if spot.bar().is_some() {
        let top = if app.chart_style == ChartStyle::Line {
            bar.close
        } else {
            bar.high
        };
        let row = chart::scale(top, lo, hi, plot.height as usize * 2) / 2;
        buf[(xs[selected], plot.y + row as u16 - 1)]
            .set_char('◆')
            .set_style(Style::new().fg(theme.accent).bold().reversed());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::CandleBody;
    use crate::ui::tests::fake_app;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::style::Modifier;

    fn screen(app: &App, at: i64, w: u16, h: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| {
            render(
                f,
                f.area(),
                app,
                "MSFT",
                DateTime::from_timestamp(at, 0).unwrap(),
            )
        })
        .unwrap();
        let buf = term.backend().buffer();
        let mut out = String::new();
        for y in 0..h {
            for x in 0..w {
                let cell = &buf[(x, y)];
                if cell.symbol() == "◆" {
                    assert!(cell.modifier.contains(Modifier::REVERSED));
                    // A marker belongs directly above the candle or line,
                    // including at the peak of the visible window.
                    let below = &buf[(x, y + 1)];
                    assert!([app.theme.up, app.theme.down, app.theme.flat].contains(&below.fg));
                }
                out.push_str(cell.symbol());
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn focuses_the_requested_symbol_and_bar_even_when_it_is_far_from_the_latest() {
        let mut app = fake_app();
        let first = app.data["MSFT"].candles[0].ts;
        app.data.get_mut("MSFT").unwrap().quote.price = 9999.0;
        for (style, body) in [
            (ChartStyle::Candles, CandleBody::Thin),
            (ChartStyle::Candles, CandleBody::Thick),
            (ChartStyle::Line, CandleBody::Thin),
        ] {
            app.chart_style = style;
            app.candle_body = body;
            for (w, h) in [(32, 6), (50, 9), (100, 19)] {
                for (i, close) in [(1, "400.50"), (29, "414.50")] {
                    let s = screen(&app, first + i * 300 + 10, w, h);
                    assert!(
                        s.contains("MSFT 5m") && s.contains(&format!("Story bar · close {close}")),
                        "{s}"
                    );
                    assert_eq!(s.matches('◆').count(), 1, "{s}");
                    assert!(!s.contains("9999"), "{s}");
                }
            }
        }
        assert_eq!(app.selected_symbol(), "AAPL");
    }

    #[test]
    fn after_the_bell_uses_the_next_session_and_never_clamps_at_the_edges() {
        let mut app = fake_app();
        let ts = |at: &str| DateTime::parse_from_rfc3339(at).unwrap().timestamp();
        app.interval = Interval::M60;
        let bars = &mut app.data.get_mut("MSFT").unwrap().candles;
        bars.truncate(2);
        bars[0].ts = ts("2026-12-08T15:30:00-05:00");
        bars[1].ts = ts("2026-12-09T09:30:00-05:00");
        let s = screen(&app, ts("2026-12-08T16:05:00-05:00"), 56, 12);
        assert!(
            s.contains("Next bar · close 400.50")
                && s.contains("09 Dec 09:30 ET")
                && s.contains('◆'),
            "{s}"
        );
        for (at, note) in [
            ("2026-12-08T15:29:59-05:00", "older than this chart"),
            ("2026-12-09T10:30:00-05:00", "no bar since this story yet"),
        ] {
            let s = screen(&app, ts(at), 56, 12);
            assert!(s.contains(note) && !s.contains('◆'), "{s}");
        }
    }

    #[test]
    fn a_weekend_story_points_to_mondays_open_after_friday_is_trimmed() {
        let mut app = fake_app();
        let ts = |at: &str| DateTime::parse_from_rfc3339(at).unwrap().timestamp();
        app.range = crate::domain::Range::D1;
        app.interval = Interval::M5;
        let bars = &mut app.data.get_mut("MSFT").unwrap().candles;
        bars.truncate(3);
        bars[0].ts = ts("2026-12-04T15:55:00-05:00");
        bars[1].ts = ts("2026-12-07T09:30:00-05:00");
        bars[2].ts = ts("2026-12-07T09:35:00-05:00");
        let s = screen(&app, ts("2026-12-06T12:00:00-05:00"), 56, 12);
        assert!(
            s.contains("Next bar · close 400.50")
                && s.contains("07 Dec 09:30 ET")
                && s.contains('◆'),
            "{s}"
        );
        let s = screen(&app, ts("2026-12-04T15:56:00-05:00"), 56, 12);
        assert!(
            s.contains("older than this chart") && !s.contains('◆'),
            "{s}"
        );
    }

    #[test]
    fn a_daily_bar_stamped_at_midnight_still_starts_at_the_bell() {
        let mut app = fake_app();
        app.interval = Interval::D1;
        let bars = &mut app.data.get_mut("MSFT").unwrap().candles;
        bars.truncate(1);
        let midnight = DateTime::parse_from_rfc3339("2026-12-09T00:00:00-05:00")
            .unwrap()
            .timestamp();
        bars[0].ts = midnight;
        let s = screen(&app, midnight + 8 * 3600, 40, 10);
        assert!(s.contains("Next bar") && s.contains('◆'), "{s}");
        let s = screen(&app, midnight + 10 * 3600, 40, 10);
        assert!(s.contains("Story bar") && s.contains('◆'), "{s}");
    }

    #[test]
    fn a_forming_bar_is_not_labeled_as_a_close() {
        let mut app = fake_app();
        let now = app.data["MSFT"].candles.last().unwrap().ts + 90;
        app.frozen_now = DateTime::from_timestamp(now, 0);
        let s = screen(&app, now - 20, 45, 10);
        assert!(s.contains("Story bar · last 414.50"), "{s}");
        app.data.clear();
        assert!(screen(&app, now, 45, 10).contains("Loading price history"));
    }
}
