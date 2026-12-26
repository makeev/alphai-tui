use super::*;
use crate::domain::PriceFeed;

fn candle_frame(app: &App, height: u16) -> ratatui::buffer::Buffer {
    let mut terminal = Terminal::new(TestBackend::new(100, height)).unwrap();
    terminal
        .draw(|f| {
            ui::chart::render_price_chart(f, f.area(), app);
        })
        .unwrap();
    terminal.backend().buffer().clone()
}

fn glyph_count(frame: &ratatui::buffer::Buffer, glyphs: &str) -> usize {
    frame
        .content()
        .iter()
        .filter(|c| {
            c.symbol()
                .chars()
                .next()
                .is_some_and(|ch| glyphs.contains(ch))
        })
        .count()
}

/// Thin candles replace every block body with strokes, and the default
/// stays the half-block chart.
#[test]
fn thin_candles_draw_strokes_instead_of_blocks() {
    let mut app = fake_app();
    app.show_volume = false;
    app.show_rsi = false;
    assert_eq!(app.candle_body, crate::app::CandleBody::Thick);
    let thick = candle_frame(&app, 35);
    assert!(glyph_count(&thick, "█▀▄") > 0);
    assert_eq!(glyph_count(&thick, "┃╿╽╹╻"), 0);
    app.candle_body = crate::app::CandleBody::Thin;
    let thin = candle_frame(&app, 35);
    assert_eq!(glyph_count(&thin, "█▀▄"), 0);
    assert!(glyph_count(&thin, "┃╿╽╹╻") > 0);
    // The line chart has no bodies to thin.
    app.chart_style = ChartStyle::Line;
    assert_eq!(glyph_count(&candle_frame(&app, 35), "┃╿╽╹╻"), 0);
}

/// With room for wide bodies, thin candles fill one column per slot and
/// the volume bars under them do too.
#[test]
fn thin_candles_keep_volume_bars_to_one_column() {
    let mut app = fake_app();
    app.show_rsi = false;
    app.show_sma = false;
    for c in app.data.get_mut("AAPL").unwrap().candles.iter_mut() {
        c.volume = Some(1_000.0 + c.close);
    }
    app.data.get_mut("AAPL").unwrap().candles.truncate(8);
    let widest_run = |frame: &ratatui::buffer::Buffer, glyphs: &str| {
        let area = frame.area;
        let mut best = 0;
        for y in 0..area.height {
            let mut run = 0;
            for x in 0..area.width {
                let ch = frame[(x, y)].symbol().chars().next().unwrap_or(' ');
                run = if glyphs.contains(ch) { run + 1 } else { 0 };
                best = best.max(run);
            }
        }
        best
    };
    let thick = candle_frame(&app, 35);
    assert!(widest_run(&thick, "█▀▄▁▂▃▅▆▇") >= 2, "bodies are wide here");
    app.candle_body = crate::app::CandleBody::Thin;
    let thin = candle_frame(&app, 35);
    assert_eq!(widest_run(&thin, "█▁▂▃▄▅▆▇┃╿╽╹╻"), 1);
}

/// The Candles row flips the chart live and Save writes `[chart] candles`
/// only while it is thin, keeping the section's other keys.
#[test]
fn settings_candles_row_persists_thin_candles() {
    let mut app = empty_app(vec!["AAPL".into()]);
    app.config.chart = Some(crate::config::ChartConfig {
        sma_fast: Some(10),
        ..Default::default()
    });
    press(&mut app, KeyCode::Char('s'));
    while !matches!(settings_rows()[app.settings.cursor], SettingsRow::Candles) {
        press(&mut app, KeyCode::Down);
    }
    let screen = render(&mut app);
    assert!(screen.contains("‹ thick ›"), "screen:\n{screen}");
    press(&mut app, KeyCode::Right);
    assert_eq!(app.candle_body, crate::app::CandleBody::Thin, "live");
    let chart = app.settings_merged_config().chart.expect("[chart] kept");
    assert_eq!(chart.candles.as_deref(), Some("thin"));
    assert_eq!(chart.sma_fast, Some(10));
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.candle_body, crate::app::CandleBody::Thick);
    let chart = app.settings_merged_config().chart.expect("[chart] kept");
    assert_eq!(chart.candles, None);
    app.config.chart = None;
    assert_eq!(app.settings_merged_config().chart, None, "no empty table");
}

#[test]
fn equal_quote_previous_close_and_alert_use_the_same_price_line() {
    let mut app = fake_app();
    app.frozen_now = Some(market_open_moment());
    app.show_sma = false;
    let data = app.data.get_mut("AAPL").unwrap();
    let last = data.candles.last_mut().unwrap();
    last.close = 211.15;
    last.low = 211.15;
    data.quote.price = 211.15;
    data.quote.prev_close = Some(211.15);
    // The tag, the previous close and the alert level share one row.
    for (alert, color) in [(false, app.theme.ref_line), (true, app.theme.warn)] {
        if alert {
            app.alerts.arm(
                "AAPL".into(),
                crate::alerts::Level::parse(">= 211.15").unwrap(),
                None,
            );
        }
        let frame = candle_frame(&app, 35);
        let y = (2..32)
            .find(|&y| (93..99).map(|x| frame[(x, y)].symbol()).collect::<String>() == "211.15")
            .expect("price tag in the right margin");
        assert_eq!(frame[(90, y)].symbol(), "─");
        assert!(
            (10..75).any(|x| {
                let cell = &frame[(x, y)];
                cell.fg == color && cell.symbol() == "╌"
            }),
            "missing matching guide on row {y}, alert={alert}"
        );
    }
}

#[test]
fn quote_and_bar_keep_their_own_price_feed_and_clock() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    app.source_delay = None;
    app.sessions = Sessions::Extended;
    let ts = chrono::DateTime::parse_from_rfc3339("2026-09-30T14:00:00Z")
        .unwrap()
        .timestamp();
    let data = app.data.get_mut("AAPL").unwrap();
    data.quote.price = 220.25;
    data.quote.currency = Some("EUR".into());
    data.quote.timing.regular = Some(ts + 1800);
    data.quote.timing.regular_feed = PriceFeed::Iex;
    for (i, bar) in data.candles.iter_mut().enumerate() {
        bar.ts = ts - (29 - i) as i64 * 300;
        bar.feed = PriceFeed::DelayedSip;
    }
    let screen = render_sized(&mut app, 160, 40);
    let rail = screen.lines().nth(1).unwrap();
    for part in ["220.25 EUR", "IEX 30 Sep 10:30"] {
        assert!(rail.contains(part), "{rail}");
    }
    let bar = screen.lines().find(|l| l.contains("Last bar")).unwrap();
    for part in ["214.50", "SIP · delayed 15m", "30 Sep 10:00 ET"] {
        assert!(bar.contains(part), "{bar}");
    }
    assert!(!screen.lines().nth(2).unwrap().contains("220.25"));
    app.show_rail = false;
    let screen = render_sized(&mut app, 160, 40);
    let title = screen.lines().nth(1).unwrap();
    assert!(
        title.contains("quote 220.25 EUR") && title.contains("+20.25"),
        "{title}"
    );
}

#[test]
fn news_keeps_the_selected_company_even_after_four_other_analyses() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::News);
    let mut a = article("Sector news", "AAPL", 9, "positive");
    let insights = a.enrichment.ai_trading_insights.as_mut().unwrap();
    let mut selected = insights.ticker_analysis[0].clone();
    selected.ticker = "aapl".into();
    selected.impact_analysis.as_mut().unwrap().summary =
        Some("Selected company explanation".into());
    insights.ticker_analysis = (0..4)
        .map(|i| {
            let mut t = selected.clone();
            t.ticker = format!("OTHER{i}");
            t.impact_analysis.as_mut().unwrap().summary = Some("Other company explanation".into());
            t
        })
        .chain(std::iter::once(selected.clone()))
        .collect();
    app.feeds
        .insert("AAPL".into(), FeedBundle::new(vec![a], None, None));
    let screen = render_sized(&mut app, 160, 45);
    let selected = screen.find("Selected company explanation").expect(&screen);
    let summary = screen.find("Summary of Sector news").expect(&screen);
    let other = screen.find("Other company explanation").expect(&screen);
    assert!(selected < summary && summary < other, "{screen}");
    assert_eq!(screen.matches("Selected company explanation").count(), 1);
}

#[test]
fn a_market_filing_names_its_company_before_the_trade_and_ai_analysis() {
    let mut a = article("Officer sold stock", "AVGO", 8, "negative");
    a.insider = Some(alphai::InsiderEvent {
        side: Some("sell".into()),
        total_value_usd: Some("250000000".into()),
        insider_name: "EXAMPLE OFFICER".into(),
        is_10b5_1: true,
        ..Default::default()
    });
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    terminal
        .draw(|f| {
            let card = ui::article::Card {
                article: &a,
                symbol: "AAPL",
                earnings: None,
                extra: Some("stake -1.9% · 16 tranches".into()),
                pages: Default::default(),
            };
            let theme = Theme::default();
            let _ = ui::article::render_pane(f, f.area(), Some(card), &[], &mut 0, &theme);
        })
        .unwrap();
    let buf = terminal.backend().buffer();
    let text: String = (0..24)
        .map(|y| (0..80).map(|x| buf[(x, y)].symbol()).collect::<String>() + "\n")
        .collect();
    assert!(
        text.lines()
            .nth(1)
            .unwrap()
            .contains("AVGO · EXAMPLE OFFICER"),
        "{text}"
    );
    let trade = text.find("SELL $250.0M · 10b5-1 plan").expect(&text);
    let stake = text.find("stake -1.9% · 16 tranches").expect(&text);
    let ai = text.find("AVGO · AI impact").expect(&text);
    assert!(trade < stake && stake < ai);
    assert!(
        !text.contains("AAPL"),
        "the watchlist ticker leaked into another company's filing"
    );
}
