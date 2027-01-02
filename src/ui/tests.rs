mod alerts;
mod brief;
mod calendar;
mod design;
mod desk;
mod events;
mod insider;
mod keycaps;
mod motion;
mod mouse;
mod news_collapse;
mod overview;
mod radar;
mod split_news;
mod summary;
mod themes;
mod ticker_search;

use std::sync::{Arc, RwLock};
use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use tokio::sync::Notify;

use crate::alphai::{self, Article, FeedPayload, InsiderTrades, SentimentSummary, TRENDING_KEY};
use crate::app::{
    App, AppInit, ChartStyle, FeedBundle, NewsLayout, NewsScope, PRICE_FLASH, SettingsRow,
    settings_rows,
};
use crate::category::{self, Categories};
use crate::config::{ChartDefaults, Config, UiDefaults};
use crate::domain::{Candle, Interval, Quote, Range, Sessions, TickerData};
use crate::poller::SourceEvent;
use crate::portfolio::Position;
use crate::source::extended::ExtendedSource;
use crate::source::make_source;
use crate::theme::Theme;
use crate::ui;

/// A quote carrying only what a test sets. The optional extras (extended
/// price, 52 week range, volume, name) default to absent, so adding one
/// more of them later does not mean editing every construction site.
fn plain_quote(symbol: &str, price: f64, prev_close: Option<f64>, currency: Option<&str>) -> Quote {
    Quote {
        name: None,
        timing: Default::default(),
        symbol: symbol.into(),
        price,
        prev_close,
        currency: currency.map(Into::into),
        extended: None,
        fifty_two_week: None,
        day_range: None,
        volume: None,
    }
}

fn empty_app(symbols: Vec<String>) -> App {
    let (app, _rx) = empty_app_with_cmds(symbols);
    app
}

/// Like `empty_app`, but keeps the AlphAI command receiver alive so tests
/// can assert which fetches the app requested.
fn empty_app_with_cmds(
    symbols: Vec<String>,
) -> (App, tokio::sync::mpsc::UnboundedReceiver<alphai::Cmd>) {
    app_with_ui(symbols, UiDefaults::default())
}

fn app_with_ui(
    symbols: Vec<String>,
    ui: UiDefaults,
) -> (App, tokio::sync::mpsc::UnboundedReceiver<alphai::Cmd>) {
    let (_tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let (alphai_tx, alphai_rx) = tokio::sync::mpsc::unbounded_channel();
    let source = make_source("yahoo", &Config::default()).unwrap();
    let app = App::new(AppInit {
        positions: Vec::new(),
        shared_symbols: Arc::new(RwLock::new(symbols.clone())),
        symbols,
        sessions: Sessions::Regular,
        source: Arc::new(RwLock::new(source)),
        source_name: "yahoo",
        range: Range::D1,
        interval: Interval::M5,
        params: Arc::new(RwLock::new((Range::D1, Interval::M5, Sessions::Regular))),
        every: Arc::new(RwLock::new(std::time::Duration::from_secs(15))),
        rx,
        refresh: Arc::new(Notify::new()),
        alphai_tx,
        config: Config::default(),
        config_path: None,
        theme: Theme::default(),
        theme_name: crate::theme::DEFAULT_PRESET,
        chart: ChartDefaults::default(),
        ui,
        keymap: crate::keymap::Keymap::default(),
        alphai_enabled: true,
        config_error: None,
        source_fallback: true,
    });
    (app, alphai_rx)
}

/// Isolate feed-budget tests from the calendar's independent global fetch.
/// Fresh empty calendars for the app's own clock: a test that freezes the
/// clock freezes it first, or the window misses the frozen day and the
/// calendar asks for itself again.
fn cache_empty_calendar(app: &mut App) {
    let today = crate::market::et_time(app.now()).date();
    app.calendar = Some(crate::app::CalendarSlot {
        events: Vec::new(),
        fetched: Instant::now(),
        from: today - chrono::Duration::days(7),
        to: today + chrono::Duration::days(46),
    });
    app.report_calendar.sync(app.polled_symbols(), today);
    for slot in &mut app.report_calendar.slots {
        slot.covered = true;
        slot.fetched = Some(Instant::now());
    }
}

fn current_source(app: &App) -> Arc<dyn crate::source::DataSource> {
    app.price_source()
}

#[test]
fn late_results_from_an_old_candle_request_are_discarded() {
    let mut app = fake_app();
    let source = current_source(&app);
    let original = app.data["AAPL"].quote.price;
    let mut data = app.data["AAPL"].clone();
    data.quote.price = 999.0;
    app.apply(SourceEvent::Data {
        params: Some((Range::D1, Interval::M5, Sessions::Extended)),
        source: source.clone(),
        symbol: "AAPL".into(),
        data,
    });
    assert_eq!(app.data["AAPL"].quote.price, original);
    app.apply(SourceEvent::Error {
        params: Some((Range::D5, Interval::M15, Sessions::Regular)),
        source,
        symbol: "AAPL".into(),
        error: "old request failed".into(),
    });
    assert!(!app.errors.contains_key("AAPL"));
}

#[test]
fn session_backgrounds_and_time_grid_share_all_three_panels() {
    use crate::domain::PriceFeed;
    let mut app = empty_app(vec!["AAPL".into()]);
    app.sessions = Sessions::Extended;
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    app.show_news_markers = false;
    app.theme = Theme::resolve(None, Some("catppuccin-mocha"), &mut Vec::new()).0;
    // One extended day of 15m bars (04:00 to 20:00 ET): 22 pre-market, 26
    // regular from IEX, 16 after-hours. Bars are never merged, so the wide
    // terminal must have room for all 64 of them.
    app.interval = Interval::M15;
    let first = chrono::DateTime::parse_from_rfc3339("2026-09-11T08:00:00Z")
        .unwrap()
        .timestamp();
    let candles: Vec<_> = (0..64)
        .map(|i| {
            let price = 100.0 + i as f64 * 0.05 + (i as f64 / 4.0).sin();
            Candle {
                ts: first + i * 900,
                open: price,
                high: price + 0.3,
                low: price - 0.2,
                close: price + (i as f64 / 3.0).sin() * 0.15,
                volume: Some(100.0 + (i % 13) as f64 * 100.0),
                feed: if (22..48).contains(&i) {
                    PriceFeed::Iex
                } else {
                    PriceFeed::DelayedSip
                },
            }
        })
        .collect();
    app.data.insert(
        "AAPL".into(),
        TickerData {
            quote: plain_quote("AAPL", 103.0, Some(99.5), Some("USD")),
            candles,
        },
    );
    for style in [ChartStyle::Candles, ChartStyle::Line] {
        app.chart_style = style;
        for (width, height) in [(200, 44), (80, 34), (44, 22), (20, 12)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal.draw(|f| ui::draw(f, &mut app)).unwrap();
            let buffer = terminal.backend().buffer();
            if width != 200 {
                continue;
            }
            let lines: Vec<String> = (0..height)
                .map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect())
                .collect();
            let text = lines.join("\n");
            assert!(text.contains("09:30") && text.contains("16:00"), "{text}");
            assert!(text.contains("SIP · delayed 15m"), "{text}");
            let vol = lines
                .iter()
                .position(|line| line.contains(" Vol "))
                .unwrap() as u16
                + 1;
            let rsi = lines
                .iter()
                .position(|line| line.contains(" RSI("))
                .unwrap() as u16
                + 1;
            let price = lines
                .iter()
                .position(|line| line.contains("SMA20"))
                .unwrap() as u16
                + 2;
            // The panels under the price take the session as a one-row
            // band along their bottom, the row above their bottom border.
            let band = |top: u16| {
                (top..height)
                    .find(|y| lines[*y as usize].starts_with('╰'))
                    .unwrap()
                    - 1
            };
            let (vol_band, rsi_band) = (band(vol), band(rsi));
            assert!(vol_band > vol && rsi_band > rsi, "{text}");
            for color in [app.theme.pre_market_bg, app.theme.post_market_bg] {
                let cols = |y| {
                    (0..width)
                        .filter(|x| buffer[(*x, y)].bg == color)
                        .collect::<Vec<_>>()
                };
                assert!(!cols(price).is_empty(), "session background missing");
                assert_eq!(cols(price), cols(vol_band), "volume session columns differ");
                assert_eq!(cols(price), cols(rsi_band), "RSI session columns differ");
                assert!(cols(vol).is_empty(), "volume shaded above its band");
                assert!(cols(rsi).is_empty(), "RSI shaded above its band");
            }
            if let Ok(dir) = std::env::var("ALPHAI_TEST_RENDER_DIR") {
                let cells: Vec<_> = (0..height).flat_map(|y| (0..width).map(move |x| {
                    let cell = &buffer[(x, y)];
                    serde_json::json!({"x":x,"y":y,"text":cell.symbol(),"fg":format!("{:?}",cell.fg),"bg":format!("{:?}",cell.bg)})
                })).collect();
                let name = if style == ChartStyle::Candles {
                    "candles"
                } else {
                    "line"
                };
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(
                    std::path::Path::new(&dir).join(format!("{name}.json")),
                    serde_json::to_vec(
                        &serde_json::json!({"width":width,"height":height,"cells":cells}),
                    )
                    .unwrap(),
                )
                .unwrap();
            }
        }
    }
}

#[test]
fn short_premarket_charts_use_the_plot_width_at_every_interval() {
    use crate::domain::PriceFeed;
    let mut app = empty_app(vec!["AAPL".into()]);
    app.sessions = Sessions::Extended;
    app.show_sma = false;
    app.show_volume = false;
    app.show_rsi = false;
    app.show_news_markers = false;
    let first = chrono::DateTime::parse_from_rfc3339("2026-09-14T08:00:00Z")
        .unwrap()
        .timestamp();
    let mut starts = Vec::new();
    for interval in [Interval::M15, Interval::M5, Interval::M30] {
        app.interval = interval;
        let candles: Vec<_> = (0..7200 / interval.secs())
            .map(|i| Candle {
                ts: first + i * interval.secs(),
                open: 100.0 + i as f64 * 0.1,
                high: 100.3 + i as f64 * 0.1,
                low: 99.8 + i as f64 * 0.1,
                close: 100.2 + i as f64 * 0.1,
                feed: PriceFeed::Yahoo,
                ..Default::default()
            })
            .collect();
        app.data.insert(
            "AAPL".into(),
            TickerData {
                quote: plain_quote("AAPL", 100.0, None, Some("USD")),
                candles,
            },
        );
        for style in [ChartStyle::Candles, ChartStyle::Line] {
            app.chart_style = style;
            let mut terminal = Terminal::new(TestBackend::new(160, 24)).unwrap();
            terminal
                .draw(|f| {
                    ui::chart::render_chart(f, f.area(), &app);
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            let first_x = (1..159)
                .find(|&x| {
                    (1..21).any(|y| {
                        let cell = &buffer[(x, y)];
                        let glyph = cell.symbol().chars().next().unwrap_or(' ');
                        (candle_body_glyph(glyph)
                            || matches!(glyph, '│' | '╷' | '╵' | '\u{2801}'..='\u{28ff}'))
                            && [app.theme.up, app.theme.down, app.theme.flat].contains(&cell.fg)
                    })
                })
                .unwrap();
            starts.push((interval, style, first_x));
        }
    }
    assert!(
        starts.iter().all(|(_, _, x)| *x <= 10),
        "first plotted column: {starts:?}"
    );
}

fn press(app: &mut App, code: KeyCode) {
    app.handle_key(KeyEvent::from(code));
}

/// A cell only candlesticks produce: the upper half block is not part of the
/// table sparkline glyph ramp, and the line chart is pure Braille.
fn candle_body_glyph(ch: char) -> bool {
    matches!(ch, '█' | '▀' | '▄')
}

fn has_candles(screen: &str) -> bool {
    panels(screen).chars().any(candle_body_glyph)
}

/// The screen from the first framed panel down, dropping the header and the
/// quote rail. Both draw glyphs of their own: the rail ends in a sparkline
/// whose full bar is `█`, and which zones it has room for depends on the
/// market session, so a whole-screen scan for candle bodies read the rail on a
/// weekday and not on a weekend.
fn panels(screen: &str) -> &str {
    screen.find('╭').map_or(screen, |at| &screen[at..])
}

pub(super) fn fake_app() -> App {
    let mut app = empty_app(vec!["AAPL".into(), "MSFT".into()]);
    for (symbol, base) in [("AAPL", 200.0), ("MSFT", 400.0)] {
        let candles: Vec<Candle> = (0..30)
            .map(|i| {
                let close = base + i as f64 * 0.5;
                Candle {
                    feed: Default::default(),
                    ts: 1_700_000_000 + i * 300,
                    open: close - 0.2,
                    high: close + 0.3,
                    low: close - 0.4,
                    close,
                    // Uneven on purpose: equal volumes render as one solid
                    // block and would hide bar-height bugs.
                    volume: Some(1000.0 + (i % 5) as f64 * 400.0),
                }
            })
            .collect();
        let price = candles.last().unwrap().close;
        app.data.insert(
            symbol.into(),
            TickerData {
                quote: plain_quote(symbol, price, Some(base), Some("USD")),
                candles,
            },
        );
    }
    app
}

fn article(title: &str, ticker: &str, score: i64, sentiment: &str) -> Article {
    serde_json::from_str(&format!(
        r#"{{
          "original": {{
            "title": "{title}",
            "url": "https://example.com/a",
            "time_published": "2026-07-10T12:00:00Z",
            "summary": "Summary of {title}.",
            "source_domain": "example.com"
          }},
          "enrichment": {{
            "category": "earnings",
            "tickers": ["{ticker}"],
            "relevance_score": {score},
            "ai_trading_insights": {{
              "ticker_analysis": [
                {{"ticker": "{ticker}", "impact_analysis": {{
                  "sentiment": "{sentiment}",
                  "confidence": "high",
                  "price_impact_prediction": "+2-4% near term",
                  "summary": "Impact summary for {title}."
                }}}}
              ],
              "news_trading_value": {{
                "actionability_score": "high",
                "information_novelty": 7,
                "timing_relevance": "pre-market"
              }},
              "alternative_perspectives": {{
                "contrarian_view": "Priced in already.",
                "overlooked_factors": "Margins are thinning."
              }}
            }},
            "news_context_enhancement": {{
              "background_context": "Follows last quarter's beat.",
              "key_entities": [
                {{"name": "Acme", "type": "company", "description": "widget maker"}}
              ],
              "market_relevance_summary": "Read-through for the sector."
            }}
          }}
        }}"#
    ))
    .unwrap()
}

/// A story-collapsed row as the market and trending feeds return them: two
/// tickers and an outlet count.
fn market_article(title: &str, sources: i64) -> Article {
    let mut a = article(title, "AAPL", 8, "positive");
    a.enrichment.tickers.push("MSFT".into());
    a.sources_count = Some(sources);
    a
}

/// A Form 4 row: templated title, ownership form, no AI enrichment (the
/// sentiment glyph must come from the title fallback).
fn filing(title: &str, form: &str) -> Article {
    serde_json::from_str(&format!(
        r#"{{
          "original": {{
            "title": "{title}",
            "url": "https://example.com/f",
            "time_published": "2026-07-10T12:00:00Z",
            "summary": "Summary of {title}.",
            "source_domain": "sec.gov",
            "ownership_form": "{form}"
          }},
          "enrichment": {{"category": "insider", "tickers": ["AAPL"], "relevance_score": 7}}
        }}"#
    ))
    .unwrap()
}

fn render(app: &mut App) -> String {
    render_sized(app, 100, 30)
}

fn render_sized(app: &mut App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|f| ui::draw(f, app)).unwrap();
    let buffer = terminal.backend().buffer().clone();
    let area = buffer.area;
    let mut out = String::new();
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            out.push_str(buffer.cell((x, y)).unwrap().symbol());
        }
        out.push('\n');
    }
    out
}

#[test]
fn table_view_shows_quotes() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Table);
    let screen = render(&mut app);
    assert!(screen.contains("Watchlist"), "screen:\n{screen}");
    assert!(screen.contains("AAPL"), "screen:\n{screen}");
    assert!(screen.contains("214.50"), "screen:\n{screen}"); // 200 + 29*0.5
    assert!(screen.contains("+14.50"), "screen:\n{screen}");
    assert!(screen.contains("+7.25%"), "screen:\n{screen}");
    assert!(screen.contains("▶"), "selection marker missing:\n{screen}");
}

/// The extended column earns its width only while there is a late print
/// to put in it, so it has to appear and disappear with the data rather
/// than sit empty through the session.
#[test]
fn table_shows_the_extended_column_only_when_a_row_has_one() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Table);
    assert!(
        !render(&mut app).contains("Ext"),
        "no row has a late print yet"
    );

    if let Some(data) = app.data.get_mut("AAPL") {
        // 214.50 in the session, 216.65 after the bell: +1.00%.
        data.quote.extended = Some(216.65);
    }
    let screen = render(&mut app);
    assert!(screen.contains("Ext"), "screen:\n{screen}");
    assert!(screen.contains("+1.00%"), "screen:\n{screen}");
    // MSFT has no late print, and an empty cell says that better than a
    // dash, which would read as missing data.
    assert!(!screen.contains("—"), "screen:\n{screen}");
}

/// The watchlist used to be reachable only through CLI arguments or a
/// hand-edited config, so following a name someone mentioned meant
/// quitting the app.
#[test]
fn a_adds_a_ticker_and_the_poller_sees_it() {
    let mut app = fake_app();
    press(&mut app, KeyCode::Char('a'));
    assert!(app.prompt.open);
    for c in "nvda".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    press(&mut app, KeyCode::Enter);

    assert!(!app.prompt.open);
    assert_eq!(app.symbols, vec!["AAPL", "MSFT", "NVDA"], "upper-cased");
    assert_eq!(app.selected, 2, "the new ticker is selected");
    // The poller reads its watchlist from the shared handle, so an add
    // that stops at `app.symbols` would never be polled.
    assert_eq!(*app.shared_symbols.read().unwrap(), app.symbols);
}

#[test]
fn adding_an_instrument_name_keeps_it_out_of_the_watchlist() {
    let mut app = fake_app();
    press(&mut app, KeyCode::Char('a'));
    for c in "NASDAQ COMPOSITE".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    press(&mut app, KeyCode::Enter);

    assert!(
        app.prompt.open,
        "the name needs correcting before it is added"
    );
    assert_eq!(app.prompt.input, "NASDAQ COMPOSITE");
    assert_eq!(app.symbols, vec!["AAPL", "MSFT"]);
    assert_eq!(*app.shared_symbols.read().unwrap(), app.symbols);
    assert_eq!(app.selected, 0);
    assert!(app.config.watchlist.is_empty(), "nothing was saved");
    assert!(
        render(&mut app).contains("use a ticker without spaces, e.g. AAPL"),
        "the prompt must show a usable correction"
    );
    // Correcting the input in place must still add an index ticker.
    for _ in 0..app.prompt.input.len() {
        press(&mut app, KeyCode::Backspace);
    }
    for c in "^ixic".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    press(&mut app, KeyCode::Enter);
    assert!(!app.prompt.open, "{:?}", app.prompt.error);
    assert_eq!(app.selected_symbol(), "^IXIC");
    assert_eq!(*app.shared_symbols.read().unwrap(), app.symbols);
}

/// Typing has to win over the key bindings while the prompt is open, or a
/// ticker with a bound letter in it cannot be typed at all.
#[test]
fn the_prompt_swallows_action_keys() {
    let mut app = fake_app();
    press(&mut app, KeyCode::Char('a'));
    for c in "ddog".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    assert_eq!(app.prompt.input, "ddog");
    assert_eq!(app.symbols.len(), 2, "nothing was removed by the d keys");
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.symbols, vec!["AAPL", "MSFT", "DDOG"]);
}

#[test]
fn adding_a_ticker_twice_says_so_and_moves_the_cursor() {
    let mut app = fake_app();
    app.selected = 0;
    press(&mut app, KeyCode::Char('a'));
    for c in "MSFT".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    press(&mut app, KeyCode::Enter);

    assert!(app.prompt.open, "stays open with the message");
    assert!(
        app.prompt.error.is_some_and(|e| e.contains("MSFT")),
        "the reason has to name the ticker"
    );
    assert_eq!(app.symbols.len(), 2, "no duplicate row");
    assert_eq!(app.selected, 1, "cursor moved to where it already is");
}

#[test]
fn d_removes_the_selected_ticker_but_never_the_last_one() {
    let mut app = fake_app();
    app.selected = 1;
    press(&mut app, KeyCode::Char('d'));
    assert_eq!(app.symbols, vec!["AAPL"]);
    assert_eq!(app.selected, 0, "cursor followed the shrinking list");
    assert_eq!(*app.shared_symbols.read().unwrap(), app.symbols);
    assert!(!app.data.contains_key("MSFT"), "stale price dropped");

    // Every view indexes the watchlist by the selection, so emptying it
    // would panic rather than show an empty state.
    press(&mut app, KeyCode::Char('d'));
    assert_eq!(app.symbols, vec!["AAPL"]);
}

#[test]
fn removal_prefers_the_actual_cursor_when_a_ticker_occurs_twice() {
    let mut app = empty_app(vec!["AAPL".into(), "MSFT".into(), "AAPL".into()]);
    app.selected = 2;
    press(&mut app, KeyCode::Char('d'));
    assert_eq!(app.symbols, ["AAPL", "MSFT"]);
}

#[test]
fn escape_closes_the_prompt_without_adding() {
    let mut app = fake_app();
    press(&mut app, KeyCode::Char('a'));
    for c in "TSLA".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    press(&mut app, KeyCode::Esc);
    assert!(!app.prompt.open);
    assert_eq!(app.symbols, vec!["AAPL", "MSFT"]);
}

/// The point of the view: every ticker's shape at once, which the table's
/// one-row sparkline cannot give.
#[test]
fn summary_view_charts_every_ticker() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Summary);
    let screen = render(&mut app);
    assert!(screen.contains("AAPL"), "screen:\n{screen}");
    assert!(screen.contains("MSFT"), "screen:\n{screen}");
    assert!(screen.contains("214.50"), "AAPL price in the card title");
    assert!(screen.contains("414.50"), "MSFT price in the card title");
    // Braille is what the card plots with; the table's block ramp is not
    // in this view at all.
    assert!(
        screen
            .chars()
            .any(|c| ('\u{2800}'..='\u{28FF}').contains(&c)),
        "no plotted line:\n{screen}"
    );
}

#[test]
fn summary_marks_the_selected_card() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Summary);
    let first = render(&mut app);
    assert!(first.contains("▶ AAPL"), "screen:\n{first}");
    assert!(!first.contains("▶ MSFT"), "screen:\n{first}");

    press(&mut app, KeyCode::Down);
    let second = render(&mut app);
    assert!(second.contains("▶ MSFT"), "screen:\n{second}");
    assert!(!second.contains("▶ AAPL"), "screen:\n{second}");
}

/// More tickers than cards on screen: the page follows the cursor, so ↑↓
/// keep working as the only navigation without a scroll state of its own.
#[test]
fn summary_pages_with_the_cursor() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Summary);
    for extra in ["NVDA", "AMD", "TSLA", "META"] {
        app.symbols.push(extra.into());
    }
    // One card fits: 40 columns is a single column, 8 rows one row of cards.
    let first = render_sized(&mut app, 40, 8);
    assert!(first.contains("AAPL"), "screen:\n{first}");
    assert!(!first.contains("META"), "screen:\n{first}");

    app.selected = app.symbols.len() - 1;
    let last = render_sized(&mut app, 40, 8);
    assert!(last.contains("META"), "screen:\n{last}");
    assert!(!last.contains("AAPL"), "screen:\n{last}");
}

/// The extended candles are a different fetch, not a different render, so
/// the toggle has to reach the poller's parameters.
#[test]
fn e_asks_the_poller_for_the_extended_candles() {
    let mut app = fake_app();
    assert_eq!(app.sessions, Sessions::Regular);
    press(&mut app, KeyCode::Char('E'));
    assert_eq!(app.sessions, Sessions::Extended);
    assert_eq!(app.params.read().unwrap().2, Sessions::Extended);
    press(&mut app, KeyCode::Char('E'));
    assert_eq!(app.params.read().unwrap().2, Sessions::Regular);
}

/// Once pre and post market candles are drawn, folding the day's high and
/// low out of the candles stops meaning "the session". The source states
/// the session's own range, so the rail uses that.
#[test]
fn the_rail_day_range_comes_from_the_source_not_the_candles() {
    let mut app = fake_app();
    if let Some(data) = app.data.get_mut("AAPL") {
        data.quote.day_range = Some((200.0, 220.0));
        // A candle from an extended session, well outside it.
        data.candles.push(Candle {
            feed: Default::default(),
            ts: data.candles.last().unwrap().ts + 300,
            open: 214.5,
            high: 260.0,
            low: 190.0,
            close: 214.5,
            volume: None,
        });
    }
    let rail = ui::rail::text(&ui::rail::line(&app, 130, market_open_moment()));
    assert!(rail.contains("200.00"), "{rail}");
    assert!(rail.contains("220.00"), "{rail}");
    assert!(
        !rail.contains("260.00"),
        "the extended high is not the day's"
    );
}

#[test]
fn chart_view_shows_selected_symbol() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    app.selected = 1;
    let screen = render(&mut app);
    assert!(screen.contains("MSFT"), "screen:\n{screen}");
    assert!(screen.contains("414.50"), "screen:\n{screen}");
    assert!(has_candles(&screen), "no candle cells rendered:\n{screen}");
}

#[test]
fn chart_toggles_to_line_mode() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    press(&mut app, KeyCode::Char('c'));
    assert_eq!(app.chart_style, ChartStyle::Line);
    let screen = render(&mut app);
    assert!(
        screen
            .chars()
            .any(|c| ('\u{2800}'..='\u{28FF}').contains(&c)),
        "no Braille line in line mode:\n{screen}"
    );
    press(&mut app, KeyCode::Char('c'));
    assert_eq!(app.chart_style, ChartStyle::Candles);
}

/// While the newest bar is still forming, the price tag's label counts down
/// to its close; once `now` has left the bar behind, the label is plain.
#[test]
fn price_tag_counts_down_the_forming_bar() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    app.show_rail = false;
    app.interval = crate::domain::Interval::M5;
    let last = app.data["AAPL"].candles.last().unwrap().ts;
    app.frozen_now = Some(chrono::DateTime::from_timestamp(last + 139, 0).unwrap());
    let screen = render_sized(&mut app, 140, 30);
    assert!(screen.contains("quote 2:41"), "screen:\n{screen}");
    app.frozen_now = Some(chrono::DateTime::from_timestamp(last + 301, 0).unwrap());
    let screen = render_sized(&mut app, 140, 30);
    assert!(screen.contains("quote"), "screen:\n{screen}");
    assert!(!screen.contains("quote 0:"), "screen:\n{screen}");
}

/// The default 20% right margin keeps candles off the right edge and hosts
/// the last-price tag; `right_margin_pct = 0` restores the old flush layout.
#[test]
fn right_margin_frees_columns_and_hosts_the_price_tag() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    app.show_rsi = false;
    // Volume bars share the candles' glyphs; this is about the price plot.
    app.show_volume = false;
    // The tag is counted by occurrences of the price on screen, and the
    // rail prints it too.
    app.show_rail = false;
    let max_body_x = |screen: &str| {
        screen
            .lines()
            .flat_map(|l| {
                l.chars()
                    .enumerate()
                    .filter(|(_, c)| candle_body_glyph(*c))
                    .map(|(i, _)| i)
            })
            .max()
            .unwrap()
    };

    let screen = render(&mut app);
    let with_margin = max_body_x(&screen);
    // Quote, last-bar context and the tag each carry a price.
    let price_count = screen.matches("214.50").count();
    assert!(price_count >= 3, "price tag missing:\n{screen}");

    app.chart.right_margin_pct = 0;
    let screen = render(&mut app);
    let flush = max_body_x(&screen);
    assert_eq!(
        screen.matches("214.50").count(),
        price_count - 1,
        "margin off, tag still drawn:\n{screen}"
    );
    assert!(
        with_margin + 10 <= flush,
        "margin freed no columns: {with_margin} vs {flush}\n{screen}"
    );
}

/// Line mode renders with the margin (marker line into it) and without.
#[test]
fn line_mode_renders_with_and_without_margin() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    press(&mut app, KeyCode::Char('c'));
    let braille = |s: &str| s.chars().any(|c| ('\u{2800}'..='\u{28FF}').contains(&c));
    assert!(braille(&render(&mut app)), "no line with the margin on");
    app.chart.right_margin_pct = 0;
    assert!(braille(&render(&mut app)), "no line with the margin off");
}

#[test]
fn price_flash_tracks_update_direction() {
    let mut app = empty_app(vec!["AAPL".into()]);
    let source = current_source(&app);
    let data = |price: f64| SourceEvent::Data {
        params: None,
        source: source.clone(),
        symbol: "AAPL".into(),
        data: TickerData {
            quote: plain_quote("AAPL", price, Some(price), None),
            candles: vec![],
        },
    };
    app.apply(data(100.0));
    assert_eq!(
        app.price_flash_dir("AAPL"),
        None,
        "first data must not flash"
    );
    app.apply(data(101.0));
    assert_eq!(app.price_flash_dir("AAPL"), Some(true));
    app.apply(data(100.5));
    assert_eq!(app.price_flash_dir("AAPL"), Some(false));
    app.price_flash.clear();
    app.apply(data(100.5));
    assert_eq!(
        app.price_flash_dir("AAPL"),
        None,
        "unchanged price must not flash"
    );
}

/// The live quote is folded into the in-progress last candle on apply, so
/// the candle redraws with every price tick instead of waiting for the
/// source's bar series to catch up.
#[test]
fn live_quote_updates_the_last_candle() {
    use crate::domain::{PriceFeed, QuoteTiming};
    // CRWV, 7 Dec 2026, 10:30 ET, with earlier bars of the same session.
    let start = 1_796_657_400;
    let mut app = empty_app(vec!["CRWV".into()]);
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    app.interval = Interval::M15;
    app.sessions = Sessions::Extended;
    app.show_rail = false;
    app.show_rsi = false;
    let source = current_source(&app);
    let history: Vec<_> = (1..=25)
        .rev()
        .map(|i| Candle {
            feed: PriceFeed::Iex,
            ts: start - i * 900,
            open: 50.0,
            high: 54.90,
            low: 42.73,
            close: 46.0,
            volume: None,
        })
        .collect();
    let update = |app: &mut App, price: f64, elapsed: i64| {
        app.frozen_now = chrono::DateTime::from_timestamp(start + elapsed, 0);
        let mut candles = history.clone();
        candles.push(Candle {
            feed: PriceFeed::Iex,
            ts: start,
            open: 45.945,
            high: 46.42,
            low: 45.71,
            close: 46.20,
            volume: None,
        });
        app.apply(SourceEvent::Data {
            params: None,
            source: source.clone(),
            symbol: "CRWV".into(),
            data: TickerData {
                quote: Quote {
                    timing: QuoteTiming {
                        regular: Some(start + elapsed),
                        regular_feed: PriceFeed::Iex,
                        ..Default::default()
                    },
                    ..plain_quote("CRWV", price, Some(47.89), None)
                },
                candles,
            },
        });
    };
    // Price below the stale bar close: close follows, low extends down.
    update(&mut app, 45.70, 24);
    let last = app.data["CRWV"].candles.last().unwrap();
    assert_eq!((last.close, last.low, last.high), (45.70, 45.70, 46.42));
    // Price above the bar high: close follows, high extends up.
    update(&mut app, 46.515, 445);
    let last = app.data["CRWV"].candles.last().unwrap();
    assert_eq!((last.close, last.low, last.high), (46.515, 45.70, 46.515));
    // History still has neither extreme when the next trade pulls back.
    // Even the first half-cent pullback must leave the peak in place.
    for (price, elapsed) in [(46.51, 446), (46.44, 490)] {
        update(&mut app, price, elapsed);
        let last = app.data["CRWV"].candles.last().unwrap();
        assert_eq!((last.close, last.high), (price, 46.515));
    }
    let last = app.data["CRWV"].candles.last().unwrap();
    assert_eq!(
        (last.open, last.high, last.low, last.close),
        (45.945, 46.515, 45.70, 46.44)
    );
    let screen = render_sized(&mut app, 200, 37);
    assert!(has_candles(&screen) && screen.contains("46.44"), "{screen}");
    // Earlier bars stay untouched.
    assert_eq!(app.data["CRWV"].candles[0].close, 46.0);
    // Another interval can start at the very same timestamp.
    app.interval = Interval::M30;
    update(&mut app, 46.40, 510);
    let last = app.data["CRWV"].candles.last().unwrap();
    assert_eq!((last.high, last.low), (46.42, 45.71));
}

#[test]
fn price_flash_only_changes_foregrounds_and_restores_them() {
    let draw = |app: &mut App| {
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|f| ui::draw(f, app)).unwrap();
        terminal.backend().buffer().clone()
    };
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    app.frozen_now = Some(market_open_moment());
    for show_rail in [true, false] {
        app.show_rail = show_rail;
        app.price_flash.clear();
        let original = draw(&mut app);
        for (up, color) in [(true, app.theme.up), (false, app.theme.down)] {
            app.price_flash.insert("AAPL".into(), (Instant::now(), up));
            let pulsing = draw(&mut app);
            let mut changed = 0;
            for (before, after) in original.content.iter().zip(&pulsing.content) {
                if before.fg != after.fg {
                    assert_eq!(after.fg, color);
                    changed += 1;
                }
                let mut restored = after.clone();
                restored.fg = before.fg;
                assert_eq!(&restored, before, "price pulse changed more than its color");
            }
            assert!(changed >= 6, "quote price did not change color");
        }
        app.price_flash
            .insert("AAPL".into(), (Instant::now() - PRICE_FLASH, true));
        assert_eq!(
            draw(&mut app),
            original,
            "expired price pulse remains visible"
        );
    }
}

/// The candle-mode SMA overlay draws connected braille lines, not the old
/// per-column dots. RSI is off so the price panel is the only braille source.
#[test]
fn candle_sma_overlay_is_a_braille_line() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    app.show_rsi = false;
    let braille = |s: &str| s.chars().any(|c| ('\u{2800}'..='\u{28FF}').contains(&c));
    let screen = render(&mut app);
    assert!(has_candles(&screen), "not in candle mode:\n{screen}");
    assert!(braille(&screen), "no braille SMA overlay:\n{screen}");
    // Exclude the chart title and bar context, which also use separators.
    let plot: String = screen
        .lines()
        .skip(4)
        .take_while(|l| !l.starts_with('╰'))
        .collect();
    assert!(
        !plot.contains('·'),
        "old per-column SMA dots still drawn:\n{screen}"
    );
    press(&mut app, KeyCode::Char('m'));
    let screen = render(&mut app);
    assert!(
        !braille(&screen),
        "SMA hidden but braille remains:\n{screen}"
    );
}

#[test]
fn sma_toggle_hides_legend() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    let screen = render(&mut app);
    assert!(screen.contains("SMA20"), "screen:\n{screen}");
    // The 30-candle fixture cannot produce an SMA100 line, so its legend
    // label must not appear either.
    assert!(!screen.contains("SMA100"), "screen:\n{screen}");
    press(&mut app, KeyCode::Char('m'));
    let screen = render(&mut app);
    assert!(!screen.contains("SMA20"), "screen:\n{screen}");
}

/// With warm-up history behind the visible window (fetch_range over-fetches
/// for exactly this) the SMA100 legend appears; rendering also exercises the
/// candle renderer and RSI panel with a non-zero visible-window offset.
#[test]
fn sma_slow_appears_with_warmup_history() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    let candles: Vec<Candle> = (0..600)
        .map(|i| {
            let close = 200.0 + (i % 40) as f64 * 0.5;
            Candle {
                feed: Default::default(),
                ts: 1_700_000_000 + i * 300,
                open: close - 0.2,
                high: close + 0.3,
                low: close - 0.4,
                close,
                volume: Some(1000.0),
            }
        })
        .collect();
    app.data.get_mut("AAPL").unwrap().candles = candles;
    let screen = render(&mut app);
    assert!(screen.contains("SMA100"), "screen:\n{screen}");
    press(&mut app, KeyCode::Char('c'));
    let screen = render(&mut app);
    assert!(screen.contains("SMA100"), "screen:\n{screen}");
}

/// An article published at a given second, for the chart's news marks: the
/// shared helper dates every row to the same fixed moment, which no
/// candle series in these tests covers.
fn article_at(title: &str, ts: i64, score: i64, sentiment: &str) -> Article {
    let mut a = article(title, "AAPL", score, sentiment);
    a.original.time_published = chrono::DateTime::from_timestamp(ts, 0)
        .unwrap()
        .to_rfc3339();
    a
}

/// The news the app already holds for a ticker, marked on the candles it
/// was published in: shape for the AI sentiment call, and the freshest
/// headline on the bottom border. `n` takes them away again.
#[test]
fn chart_marks_the_tickers_news_on_its_candles() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    // Candle 20 of AAPL's series, and candle 6.
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(
            vec![
                article_at("Apple wins the appeal", 1_700_006_000, 9, "positive"),
                article_at("A supplier walks away", 1_700_001_900, 8, "negative"),
            ],
            None,
            None,
        ),
    );
    let screen = render(&mut app);
    // The rail draws its own arrows, so only the panels count here.
    let body = panels(&screen);
    assert!(body.contains('▲'), "bullish mark missing:\n{screen}");
    assert!(body.contains('▼'), "bearish mark missing:\n{screen}");
    assert!(
        body.contains("Apple wins the appeal"),
        "the freshest headline is not on the border:\n{screen}"
    );
    assert!(
        !body.contains("A supplier walks away"),
        "only the freshest mark is named:\n{screen}"
    );

    press(&mut app, KeyCode::Char('n'));
    assert!(!app.show_news_markers);
    let screen = render(&mut app);
    let body = panels(&screen);
    assert!(!body.contains('▲'), "mark survived the toggle:\n{screen}");
    assert!(
        !body.contains("Apple wins the appeal"),
        "headline survived the toggle:\n{screen}"
    );
}

/// A story older than the window does not get pulled onto its left edge,
/// where it would claim a move it had nothing to do with.
#[test]
fn chart_marks_ignore_news_older_than_the_window() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(
            vec![article_at(
                "Long before the window",
                1_699_900_000,
                9,
                "positive",
            )],
            None,
            None,
        ),
    );
    let body = panels(&render(&mut app)).to_string();
    assert!(!body.contains('▲'), "an old row was marked:\n{body}");
    assert!(!body.contains("Long before"), "and named:\n{body}");
}

/// Line mode cannot draw the sentiment shapes (the Chart widget owns its
/// markers), so the marks become dots in the same colors, lifted off the
/// close line so they are not hidden under it.
#[test]
fn line_mode_marks_the_news_with_dots() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(
            vec![article_at(
                "Apple wins the appeal",
                1_700_006_000,
                9,
                "positive",
            )],
            None,
            None,
        ),
    );
    press(&mut app, KeyCode::Char('c'));
    assert_eq!(app.chart_style, ChartStyle::Line);
    let body = panels(&render(&mut app)).to_string();
    assert!(body.contains('•'), "no news dot in line mode:\n{body}");
    assert!(body.contains("Apple wins the appeal"), "{body}");
}

/// The marks are a garnish on cached rows: the Chart view still fetches
/// nothing, which is what keeps the free tier's 100 requests a day intact.
#[test]
fn chart_marks_never_cost_a_request() {
    let (mut app, mut cmds) = empty_app_with_cmds(vec!["AAPL".into()]);
    cache_empty_calendar(&mut app);
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    app.ensure_alphai_data();
    assert!(
        cmds.try_recv().is_err(),
        "the chart view asked for a feed of its own"
    );
}

#[test]
fn rsi_toggle_hides_panel() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    let screen = render(&mut app);
    assert!(screen.contains("RSI(14)"), "screen:\n{screen}");
    press(&mut app, KeyCode::Char('i'));
    let screen = render(&mut app);
    assert!(!screen.contains("RSI(14)"), "screen:\n{screen}");
}

#[test]
fn rsi_panel_hidden_on_short_terminal() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    // Body height 16 is below the RSI threshold: price chart keeps it all.
    let screen = render_sized(&mut app, 100, 18);
    assert!(!screen.contains("RSI(14)"), "screen:\n{screen}");
    assert!(has_candles(&screen), "screen:\n{screen}");
}

/// `e` reweights the same two overlays: same periods, same colors, only the
/// legend and the math change.
#[test]
fn ma_type_key_switches_the_overlays_to_ema() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    let braille = |s: &str| s.chars().any(|c| ('\u{2800}'..='\u{28FF}').contains(&c));
    let screen = render(&mut app);
    assert!(screen.contains("SMA20"), "screen:\n{screen}");
    press(&mut app, KeyCode::Char('e'));
    let screen = render(&mut app);
    assert!(screen.contains("EMA20"), "screen:\n{screen}");
    assert!(!screen.contains("SMA20"), "screen:\n{screen}");
    assert!(braille(&screen), "no overlay line left:\n{screen}");
    // Line mode reads the same switch.
    press(&mut app, KeyCode::Char('c'));
    assert!(render(&mut app).contains("EMA20"), "line mode kept SMA");
    press(&mut app, KeyCode::Char('e'));
    assert!(
        render(&mut app).contains("SMA20"),
        "the toggle does not go back"
    );
}

/// The volume panel ships on and rides the `b` toggle.
#[test]
fn volume_toggle_hides_panel() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    let screen = render(&mut app);
    assert!(screen.contains("Vol"), "screen:\n{screen}");
    press(&mut app, KeyCode::Char('b'));
    let screen = render(&mut app);
    assert!(!screen.contains("Vol"), "screen:\n{screen}");
}

/// Space goes to the price chart first: RSI keeps the height at which it has
/// always appeared, and volume waits for a taller terminal.
#[test]
fn volume_panel_yields_to_the_price_chart() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    let screen = render_sized(&mut app, 100, 24);
    assert!(screen.contains("RSI(14)"), "screen:\n{screen}");
    assert!(!screen.contains("Vol"), "screen:\n{screen}");
    assert!(has_candles(&screen), "screen:\n{screen}");
    // With RSI out of the way the same terminal has room for volume.
    press(&mut app, KeyCode::Char('i'));
    let screen = render_sized(&mut app, 100, 24);
    assert!(screen.contains("Vol"), "screen:\n{screen}");
}

/// Finnhub synthesizes candles from ticks and carries no volume; an empty
/// panel would cost the price chart rows for nothing.
#[test]
fn volume_panel_absent_without_data() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    for data in app.data.values_mut() {
        for candle in &mut data.candles {
            candle.volume = None;
        }
    }
    let screen = render(&mut app);
    assert!(!screen.contains("Vol"), "screen:\n{screen}");
    assert!(has_candles(&screen), "screen:\n{screen}");
}

/// IEX is one exchange: a chart whose only counts come from it says so
/// instead of passing them off as the market's volume.
#[test]
fn single_venue_volume_is_labelled() {
    use crate::domain::PriceFeed;
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    let screen = render_sized(&mut app, 100, 40);
    assert!(!screen.contains("IEX only"), "screen:\n{screen}");
    for data in app.data.values_mut() {
        for candle in &mut data.candles {
            candle.feed = PriceFeed::Iex;
        }
    }
    let screen = render_sized(&mut app, 100, 40);
    assert!(screen.contains("IEX only"), "screen:\n{screen}");
}

/// A bar is its interval at every width. A plot too narrow for the whole
/// window shows the newest bars and counts the rest in the title; the price
/// axis follows the bars on screen, not the ones it left out.
#[test]
fn a_narrow_chart_shows_the_newest_bars_and_says_so() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    let screen = render_sized(&mut app, 120, 40);
    assert!(!screen.contains(" of 30 bars "), "screen:\n{screen}");
    assert!(has_candles(&screen), "screen:\n{screen}");
    // Without the previous close, the axis has only the bars to follow.
    app.data.get_mut("AAPL").unwrap().quote.prev_close = None;
    let screen = render_sized(&mut app, 50, 40);
    // The 50-column border cuts the title after "last 16 of 30 b".
    assert!(screen.contains("last 16 of 30"), "screen:\n{screen}");
    assert!(has_candles(&screen), "screen:\n{screen}");
    // The oldest bars (closes from 200) are off the left edge, so the
    // bottom price label sits near the newest ones instead of down at 199.
    assert!(
        !screen.contains("199."),
        "axis spans hidden bars:\n{screen}"
    );
}

/// A chart narrower than its bars draws the same bars as a wide one, fewer
/// of them: a narrower plot never means larger candles. The Split chart
/// spans the full width, so the narrow case is a narrow terminal.
#[test]
fn split_and_chart_views_draw_the_same_bars() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    let chart = render_sized(&mut app, 120, 40);
    assert!(!chart.contains(" of 30 bars "), "screen:\n{chart}");
    app.view_idx = ui::view_index(ui::ViewId::Split);
    app.split_layout = crate::app::SplitLayout::Chart;
    let split = render_sized(&mut app, 120, 40);
    assert!(!split.contains(" of 30 bars "), "screen:\n{split}");
    let narrow = render_sized(&mut app, 60, 40);
    assert!(narrow.contains(" of 30 bars "), "screen:\n{narrow}");
    assert!(has_candles(&narrow), "screen:\n{narrow}");
}

/// Every bar sits under its candle: both panels end in the same column, and
/// the right margin stays clear in both.
#[test]
fn volume_bars_share_the_candle_columns() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    let screen = render_sized(&mut app, 100, 40);
    let lines: Vec<&str> = screen.lines().collect();
    let vol_top = lines
        .iter()
        .position(|l| l.contains("Vol"))
        .expect("volume panel");
    let rsi_top = lines
        .iter()
        .position(|l| l.contains("RSI("))
        .expect("rsi panel");
    // Candle bodies are half blocks; volume bars end in any eighth.
    let max_body_x = |rows: &[&str]| {
        rows.iter()
            .flat_map(|l| {
                l.chars()
                    .enumerate()
                    .filter(|(_, c)| candle_body_glyph(*c) || matches!(c, '▁'..='█'))
                    .map(|(i, _)| i)
            })
            .max()
    };
    let chart_top = lines
        .iter()
        .position(|l| l.starts_with('╭'))
        .expect("chart panel");
    let candles = max_body_x(&lines[chart_top..vol_top]).expect("candles");
    let bars = max_body_x(&lines[vol_top + 1..rsi_top]).expect("bars");
    assert_eq!(
        candles, bars,
        "bars and candles end in different columns:\n{screen}"
    );
    // Both stop well short of the right border: that is the price margin.
    assert!(bars < 90, "the margin is not clear: {bars}\n{screen}");
}

/// Every view's footer must fit the 110-column terminal the README promises.
/// The chart hints were at 107 of them before the volume key arrived.
#[test]
fn footer_hints_fit_110_columns() {
    let mut app = fake_app();
    for (i, view) in ui::VIEWS.iter().enumerate() {
        app.view_idx = i;
        // As drawn: the footer leaves out the keys this frame's titles show.
        render_sized(&mut app, 110, 32);
        let width = crate::ui::hints_text(&app).chars().count();
        assert!(
            width <= 110,
            "{:?}: footer is {width} columns wide",
            view.id()
        );
    }
}

/// A source that has stopped answering is not a screen full of "error":
/// the last rows stay up, labelled with their age, until something live
/// replaces them.
#[test]
fn cached_rows_open_the_app_and_the_rail_says_how_old_they_are() {
    let mut app = empty_app(vec!["AAPL".into()]);
    let entry = crate::cache::Entry {
        // Two hours old, as an overnight restart would find it.
        fetched: chrono::Utc::now().timestamp() - 7_200,
        params: "1d/5m/regular".into(),
        data: TickerData {
            quote: plain_quote("AAPL", 214.5, Some(200.0), Some("USD")),
            candles: vec![
                Candle {
                    feed: Default::default(),
                    ts: 1_700_000_000,
                    open: 200.0,
                    high: 215.0,
                    low: 199.0,
                    close: 214.0,
                    volume: None,
                },
                Candle {
                    feed: Default::default(),
                    ts: 1_700_000_300,
                    open: 214.0,
                    high: 215.0,
                    low: 213.0,
                    close: 214.5,
                    volume: None,
                },
            ],
        },
    };
    app.seed_cached("AAPL".into(), entry);
    let rail = ui::rail::text(&ui::rail::line(&app, 130, market_open_moment()));
    assert!(rail.contains("214.50"), "cached price missing: {rail}");
    assert!(rail.contains("cached 2h"), "cached badge missing: {rail}");
    let narrow = ui::rail::line(&app, 32, market_open_moment());
    assert!(narrow.width() <= 32);
    assert!(
        ui::rail::text(&narrow).contains("cached 2h"),
        "freshness must outlive optional quote details"
    );

    // The first live poll retires the badge, and does not pulse: the move
    // from a two hour old price is not a tick that just happened.
    app.apply(SourceEvent::Data {
        params: None,
        source: current_source(&app),
        symbol: "AAPL".into(),
        data: TickerData {
            quote: plain_quote("AAPL", 216.0, Some(200.0), Some("USD")),
            candles: vec![Candle {
                feed: Default::default(),
                ts: 1_700_000_600,
                open: 214.5,
                high: 216.5,
                low: 214.0,
                close: 216.0,
                volume: None,
            }],
        },
    });
    let rail = ui::rail::text(&ui::rail::line(&app, 130, market_open_moment()));
    assert!(
        !rail.contains("cached"),
        "badge outlived the live poll: {rail}"
    );
    assert!(
        app.price_flash_dir("AAPL").is_none(),
        "the first live price pulsed as if it were a tick"
    );
}

/// Yahoo blocks by IP for tens of minutes and no retry shortens that, so a
/// source that has stopped answering every symbol is swapped for one that
/// still works, with the rows left on screen and a line saying what moved.
#[test]
fn a_dead_source_is_swapped_for_a_configured_one() {
    let mut app = fake_app();
    app.config.keys.insert("finnhub".into(), "test-key".into());
    for symbol in ["AAPL", "MSFT"] {
        app.apply(SourceEvent::Error {
            params: None,
            source: current_source(&app),
            symbol: symbol.into(),
            error: crate::source::yahoo::THROTTLE_MSG.into(),
        });
    }
    // One failing ticker is a bad ticker; the clock only starts when the
    // whole watchlist is down.
    assert!(app.source_trouble_since.is_some());
    app.fallback_if_stuck();
    assert_eq!(app.source_name, "yahoo", "switched before the grace period");

    app.source_trouble_since = Some(Instant::now() - std::time::Duration::from_secs(120));
    app.fallback_if_stuck();
    assert_eq!(app.source_name, "finnhub");
    assert!(app.errors.is_empty(), "errors survived the swap");
    assert!(
        app.data.contains_key("AAPL"),
        "the rows on screen were thrown away"
    );
    assert!(
        app.notice()
            .is_some_and(|n| n.contains("yahoo stopped answering, switched to finnhub")),
        "the swap went unexplained"
    );
    // Wide enough for the hints and the notice behind them: on a narrow
    // terminal the header, which names the live source for good, carries it.
    let screen = render_sized(&mut app, 200, 30);
    assert!(
        screen.contains("switched to finnhub"),
        "notice missing from the footer:\n{screen}"
    );
    assert!(screen.contains("· finnhub"), "header still names yahoo");

    // And it never walks back into the source that just failed: with only
    // those two configured there is nothing left, and the search stops
    // instead of rebuilding a client on every frame.
    for symbol in ["AAPL", "MSFT"] {
        app.apply(SourceEvent::Error {
            params: None,
            source: current_source(&app),
            symbol: symbol.into(),
            error: "finnhub API 500".into(),
        });
    }
    app.source_trouble_since = Some(Instant::now() - std::time::Duration::from_secs(120));
    app.fallback_if_stuck();
    assert_eq!(app.source_name, "finnhub", "fell back into the dead source");
}

/// With no other source configured (the keyless default is all most people
/// have), the errors stay and nothing is swapped behind the user's back.
#[test]
fn nothing_is_swapped_when_there_is_nowhere_to_go() {
    let mut app = fake_app();
    for symbol in ["AAPL", "MSFT"] {
        app.apply(SourceEvent::Error {
            params: None,
            source: current_source(&app),
            symbol: symbol.into(),
            error: "yahoo API 429".into(),
        });
    }
    app.source_trouble_since = Some(Instant::now() - std::time::Duration::from_secs(120));
    app.fallback_if_stuck();
    assert_eq!(app.source_name, "yahoo");
    assert!(app.notice().is_none(), "a notice with nothing to report");
    assert_eq!(
        app.errors.len(),
        2,
        "errors must stay on the failing source"
    );
}

/// `source_fallback = false` keeps the choice of source entirely manual.
#[test]
fn the_fallback_can_be_turned_off() {
    let mut app = fake_app();
    app.source_fallback = false;
    app.config.keys.insert("finnhub".into(), "test-key".into());
    for symbol in ["AAPL", "MSFT"] {
        app.apply(SourceEvent::Error {
            params: None,
            source: current_source(&app),
            symbol: symbol.into(),
            error: "yahoo API 429".into(),
        });
    }
    app.source_trouble_since = Some(Instant::now() - std::time::Duration::from_secs(120));
    app.fallback_if_stuck();
    assert_eq!(app.source_name, "yahoo");
}

#[test]
fn a_manual_source_change_starts_a_fresh_fallback_grace_period() {
    let mut app = fake_app();
    app.config.keys.insert("finnhub".into(), "test-key".into());
    for symbol in ["AAPL", "MSFT"] {
        app.apply(SourceEvent::Error {
            params: None,
            source: current_source(&app),
            symbol: symbol.into(),
            error: "unavailable".into(),
        });
    }
    app.source_trouble_since = Some(Instant::now() - std::time::Duration::from_secs(120));
    app.from_cache.insert("AAPL".into(), 1_700_000_000);
    app.price_flash
        .insert("AAPL".into(), (Instant::now(), true));
    app.open_settings();
    app.settings.source_choice = "finnhub".into();
    app.settings.cursor = settings_rows()
        .iter()
        .position(|row| matches!(row, SettingsRow::Save))
        .unwrap();
    press(&mut app, KeyCode::Enter);
    // No config path in this fixture: Save applies live but leaves the
    // write-error overlay open. Close it before exercising fallback.
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.source_name, "finnhub");
    assert!(
        app.source_trouble_since.is_none(),
        "the previous source's outage survived Save"
    );
    assert!(app.from_cache.is_empty());
    assert!(app.price_flash.is_empty());
    app.fallback_if_stuck();
    assert_eq!(
        app.source_name, "finnhub",
        "the manual choice was immediately undone"
    );
}

#[test]
fn saving_an_alternative_key_reenables_an_exhausted_fallback() {
    let mut app = fake_app();
    for symbol in ["AAPL", "MSFT"] {
        app.apply(SourceEvent::Error {
            params: None,
            source: current_source(&app),
            symbol: symbol.into(),
            error: "unavailable".into(),
        });
    }
    app.source_trouble_since = Some(Instant::now() - std::time::Duration::from_secs(120));
    app.fallback_if_stuck();
    assert_eq!(app.source_name, "yahoo");
    app.open_settings();
    app.settings.key_values.insert("finnhub", "test-key".into());
    app.settings.cursor = settings_rows()
        .iter()
        .position(|row| matches!(row, SettingsRow::Save))
        .unwrap();
    press(&mut app, KeyCode::Enter);
    // No config path in this fixture: Save applies live but leaves the
    // write-error overlay open. Close it before exercising fallback.
    press(&mut app, KeyCode::Esc);
    app.fallback_if_stuck();
    assert_eq!(
        app.source_name, "finnhub",
        "new credentials were never considered"
    );
}

#[test]
fn fallback_keeps_prices_labelled_and_rejects_late_responses() {
    let mut app = fake_app();
    app.config.keys.insert("finnhub".into(), "test-key".into());
    let old_source = current_source(&app);
    let data = app.data["AAPL"].clone();
    app.apply(SourceEvent::Data {
        params: None,
        source: old_source.clone(),
        symbol: "AAPL".into(),
        data: data.clone(),
    });
    for symbol in ["AAPL", "MSFT"] {
        app.apply(SourceEvent::Error {
            params: None,
            source: old_source.clone(),
            symbol: symbol.into(),
            error: "unavailable".into(),
        });
    }
    app.source_trouble_since = Some(Instant::now() - std::time::Duration::from_secs(120));
    app.fallback_if_stuck();
    assert_eq!(app.source_name, "finnhub");
    assert!(
        app.cached_age("AAPL").is_some(),
        "retained prices look live"
    );
    let mut late = data.clone();
    late.quote.price = 1.0;
    app.apply(SourceEvent::Data {
        params: None,
        source: old_source.clone(),
        symbol: "AAPL".into(),
        data: late,
    });
    app.apply(SourceEvent::Error {
        params: None,
        source: old_source,
        symbol: "AAPL".into(),
        error: "late failure".into(),
    });
    assert_eq!(app.data["AAPL"].quote.price, data.quote.price);
    assert!(app.errors.is_empty());
    assert!(app.cached_age("AAPL").is_some());
    app.apply(SourceEvent::Data {
        params: None,
        source: current_source(&app),
        symbol: "AAPL".into(),
        data,
    });
    assert!(app.cached_age("AAPL").is_none());
}

#[test]
fn replacing_credentials_rejects_the_same_providers_old_responses() {
    let mut app = fake_app();
    app.config.keys.insert("finnhub".into(), "old-key".into());
    app.open_settings();
    app.settings.source_choice = "finnhub".into();
    app.settings.cursor = settings_rows()
        .iter()
        .position(|row| matches!(row, SettingsRow::Save))
        .unwrap();
    press(&mut app, KeyCode::Enter);
    // No config path in this fixture: Save applies live but leaves the
    // write-error overlay open. Close it before exercising fallback.
    press(&mut app, KeyCode::Esc);
    let old_source = current_source(&app);
    app.open_settings();
    app.settings.key_values.insert("finnhub", "new-key".into());
    app.settings.cursor = settings_rows()
        .iter()
        .position(|row| matches!(row, SettingsRow::Save))
        .unwrap();
    press(&mut app, KeyCode::Enter);
    // No config path in this fixture: Save applies live but leaves the
    // write-error overlay open. Close it before exercising fallback.
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.source_name, old_source.name());
    app.apply(SourceEvent::Error {
        params: None,
        source: old_source,
        symbol: "AAPL".into(),
        error: "old key rejected".into(),
    });
    assert!(app.errors.is_empty());
}

#[test]
fn a_new_symbol_gets_a_chance_before_fallback() {
    let mut app = fake_app();
    app.config.keys.insert("finnhub".into(), "test-key".into());
    for symbol in ["AAPL", "MSFT"] {
        app.apply(SourceEvent::Error {
            params: None,
            source: current_source(&app),
            symbol: symbol.into(),
            error: "unavailable".into(),
        });
    }
    app.source_trouble_since = Some(Instant::now() - std::time::Duration::from_secs(120));
    press(&mut app, KeyCode::Char('a'));
    for c in "NVDA".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    press(&mut app, KeyCode::Enter);
    app.fallback_if_stuck();
    assert_eq!(app.source_name, "yahoo");
    assert!(app.source_trouble_since.is_none());
}

#[test]
fn range_keys_cycle_presets_and_update_chart_title() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    press(&mut app, KeyCode::Char('t'));
    assert_eq!((app.range, app.interval), (Range::D5, Interval::M15));
    let screen = render(&mut app);
    assert!(screen.contains(" 5d/15m "), "screen:\n{screen}");
    // Wrap backwards past the first preset.
    press(&mut app, KeyCode::Char('T'));
    press(&mut app, KeyCode::Char('T'));
    assert_eq!((app.range, app.interval), (Range::Y1, Interval::D1));
    assert!(render(&mut app).contains(" 1y/1d "));
    // Old data stays on screen until the poller answers.
    assert!(app.data.contains_key("AAPL"));
}

/// Rows stay on the window they were fetched for until the poller answers
/// the new one. Drawn on the new window, 5m bars read as 15m ones (axis,
/// visible range, the step the margin extrapolates) for as long as the
/// source takes, which on Alpaca is seconds, and then the chart jumped.
#[test]
fn a_pending_preset_draws_the_old_rows_on_their_own_window() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    let source = current_source(&app);
    let data = app.data["AAPL"].clone();
    let answer = |app: &mut App, range, interval| {
        app.apply(SourceEvent::Data {
            params: Some((range, interval, Sessions::Regular)),
            source: source.clone(),
            symbol: "AAPL".into(),
            data: data.clone(),
        })
    };
    answer(&mut app, Range::D1, Interval::M5);
    // A failure of the old window (a throttled poll, say) is not the new
    // window's: that one has not been asked for yet.
    app.apply(SourceEvent::Error {
        params: Some((Range::D1, Interval::M5, Sessions::Regular)),
        source: source.clone(),
        symbol: "AAPL".into(),
        error: "yahoo API 429".into(),
    });
    press(&mut app, KeyCode::Char('t'));
    assert_eq!(
        app.chart_window("AAPL"),
        ((Range::D1, Interval::M5, Sessions::Regular), true)
    );
    let screen = render(&mut app);
    assert!(screen.contains("loading 5d / 15m"), "screen:\n{screen}");
    assert!(!screen.contains("failed"), "screen:\n{screen}");
    // A refusal for the new window is not left reading as loading.
    app.apply(SourceEvent::Error {
        params: Some((Range::D5, Interval::M15, Sessions::Regular)),
        source: source.clone(),
        symbol: "AAPL".into(),
        error: "yahoo API 422".into(),
    });
    let screen = render(&mut app);
    assert!(screen.contains("5d / 15m failed"), "screen:\n{screen}");
    answer(&mut app, Range::D5, Interval::M15);
    assert_eq!(
        app.chart_window("AAPL"),
        ((Range::D5, Interval::M15, Sessions::Regular), false)
    );
    let screen = render(&mut app);
    assert!(!screen.contains("loading"), "screen:\n{screen}");
}

/// Switching the extended candles off needs no fetch, so the chart follows
/// the key at once. Switching them on waits for the poller, and until then
/// the title says they are loading rather than that they are off.
#[test]
fn extended_candles_leave_at_once_and_arrive_with_the_poller() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    app.show_news_markers = false;
    let source = current_source(&app);
    let open = chrono::DateTime::parse_from_rfc3339("2026-09-11T13:30:00Z")
        .unwrap()
        .timestamp();
    let bar = |ts| Candle {
        ts,
        open: 200.0,
        high: 201.0,
        low: 199.0,
        close: 200.5,
        volume: Some(1000.0),
        feed: Default::default(),
    };
    let regular: Vec<Candle> = (0..30).map(|i| bar(open + i * 300)).collect();
    // 08:00 ET, pre-market.
    let extended: Vec<Candle> = std::iter::once(bar(open - 5400))
        .chain(regular.iter().copied())
        .collect();
    let answer = |app: &mut App, sessions, candles| {
        app.apply(SourceEvent::Data {
            params: Some((Range::D1, Interval::M5, sessions)),
            source: source.clone(),
            symbol: "AAPL".into(),
            data: TickerData {
                quote: plain_quote("AAPL", 200.5, Some(199.0), Some("USD")),
                candles,
            },
        })
    };
    answer(&mut app, Sessions::Regular, regular);

    press(&mut app, KeyCode::Char('E'));
    assert!(app.chart_window("AAPL").1);
    let screen = render(&mut app);
    assert!(screen.contains("ext loading"), "screen:\n{screen}");

    answer(&mut app, Sessions::Extended, extended);
    assert!(!app.chart_window("AAPL").1);
    assert_eq!(app.data["AAPL"].candles.len(), 31);

    press(&mut app, KeyCode::Char('E'));
    assert_eq!(
        app.chart_window("AAPL"),
        ((Range::D1, Interval::M5, Sessions::Regular), false)
    );
    assert_eq!(app.data["AAPL"].candles.len(), 30);
    let screen = render(&mut app);
    // Off: the pill unlit and nothing after it.
    assert!(screen.contains("⇧E  ext "), "screen:\n{screen}");
    assert!(!screen.contains("ext loading"), "screen:\n{screen}");
}

/// Budget invariant: a range switch must wake only the price poller. The
/// visible AlphAI bundle stays cached (manual_refresh would drop it and
/// trigger a refetch on the next draw).
#[test]
fn range_switch_keeps_news_bundle() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::News);
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(
            vec![article("Apple beats expectations", "AAPL", 9, "positive")],
            None,
            None,
        ),
    );
    press(&mut app, KeyCode::Char('t'));
    assert!(
        app.feeds.contains_key("AAPL"),
        "range switch dropped the news bundle"
    );
}

#[test]
fn split_view_combines_table_chart_and_news() {
    let mut app = fake_app();
    app.split_layout = crate::app::SplitLayout::Chart;
    app.view_idx = ui::view_index(ui::ViewId::Split);
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(
            vec![article("Apple beats expectations", "AAPL", 9, "positive")],
            None,
            None,
        ),
    );
    let screen = render(&mut app);
    assert!(screen.contains("Watchlist"), "screen:\n{screen}");
    assert!(
        screen.contains('▀'),
        "no candle chart in split view:\n{screen}"
    );
    assert!(screen.contains("News  f  AAPL"), "screen:\n{screen}");
    assert!(
        screen.contains("Apple beats expectations"),
        "screen:\n{screen}"
    );
}

#[test]
fn split_without_a_key_keeps_the_chart_and_watchlist_visible() {
    let mut app = fake_app();
    app.alphai_enabled = false;
    app.view_idx = ui::view_index(ui::ViewId::Split);
    for layout in crate::app::SplitLayout::ALL {
        app.split_layout = layout;
        for (width, height) in [(80, 24), (110, 32), (160, 45)] {
            let screen = render_sized(&mut app, width, height);
            assert!(
                screen.contains("Watchlist") && has_candles(&screen),
                "{layout:?}\n{screen}"
            );
            assert!(
                screen.contains("alphai.io") && screen.contains("Connect AlphAI"),
                "{layout:?}\n{screen}"
            );
        }
    }
    press(&mut app, KeyCode::Char('s'));
    assert!(app.settings.open && !app.settings.editing && app.settings.cursor == 0);
}

#[test]
fn split_view_drops_news_panel_on_tiny_terminal() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Split);
    let mut terminal = Terminal::new(TestBackend::new(100, 12)).unwrap();
    terminal.draw(|f| ui::draw(f, &mut app)).unwrap();
    let buffer = terminal.backend().buffer().clone();
    let mut screen = String::new();
    for y in 0..12 {
        for x in 0..100 {
            screen.push_str(buffer.cell((x, y)).unwrap().symbol());
        }
        screen.push('\n');
    }
    assert!(screen.contains("Watchlist"), "screen:\n{screen}");
    assert!(
        !screen.contains("News ·"),
        "news strip should be hidden:\n{screen}"
    );
}

/// Every view registers a distinct ViewId (a duplicate would make
/// `view_index` land on the wrong tab) and carries footer hints.
#[test]
fn view_ids_are_unique_and_indexable() {
    for (i, view) in ui::VIEWS.iter().enumerate() {
        assert_eq!(
            ui::view_index(view.id()),
            i,
            "duplicate ViewId {:?}",
            view.id()
        );
        assert!(
            !view.hints().is_empty(),
            "{:?}: empty footer hints",
            view.id()
        );
    }
}

/// The footer renders the keys actually bound in the keymap, in the
/// traditional shapes ("↑↓ select", "c/m/i/b/e/n chart"), each on its plate.
#[test]
fn footer_shows_bound_keys() {
    let mut app = fake_app();
    app.split_layout = crate::app::SplitLayout::Chart;
    let screen = render(&mut app);
    assert!(screen.contains("q  quit"), "screen:\n{screen}");
    assert!(screen.contains("tab/0-9  view"), "screen:\n{screen}");
    assert!(screen.contains("↑↓  select"), "screen:\n{screen}");
    // The chart's own keys sit on its toolbar this frame, so the footer
    // leaves them out rather than naming them twice.
    assert!(!screen.contains("c/m/i/b/e/n"), "screen:\n{screen}");
    app.view_idx = ui::view_index(ui::ViewId::News);
    let screen = render(&mut app);
    assert!(screen.contains("⏎  open"), "screen:\n{screen}");
    // The layout key lives in the list's title, beside the layouts.
    assert!(screen.contains(" x  chart"), "screen:\n{screen}");
}

/// A `[keybindings]` remap flows through to the footer and to dispatch:
/// the hint shows the new key and pressing it fires the action.
#[test]
fn footer_and_dispatch_follow_a_remap() {
    let mut app = fake_app();
    let mut warnings = Vec::new();
    app.keymap = crate::keymap::Keymap::from_config(
        [("open", vec!["w"]), ("card", vec!["u"])],
        &mut warnings,
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    app.view_idx = ui::view_index(ui::ViewId::News);
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(
            vec![article("Apple beats expectations", "AAPL", 9, "positive")],
            None,
            None,
        ),
    );
    let screen = render(&mut app);
    assert!(screen.contains("w  open"), "screen:\n{screen}");
    assert!(!screen.contains("⏎  open"), "screen:\n{screen}");
    // The new key drives the action, the old one is gone.
    press(&mut app, KeyCode::Char('v'));
    assert!(
        !app.article_overlay.open,
        "the replaced default still fired"
    );
    press(&mut app, KeyCode::Char('u'));
    assert!(app.article_overlay.open, "the remapped key did not fire");
}

/// ? opens the help overlay listing every action with its live keys and
/// its [keybindings] name; esc closes it, q still quits. The coverage walk
/// over ACTIONS keeps the table exhaustive: a new action cannot ship
/// without a help row.
#[test]
fn help_overlay_lists_every_action() {
    let mut app = fake_app();
    press(&mut app, KeyCode::Char('?'));
    assert!(app.help.open);
    let screen = render_sized(&mut app, 110, 32);
    assert!(
        screen
            .lines()
            .any(|row| row.contains("Global") && row.contains("Watchlist & portfolio"))
    );
    // Read the last field of each half of the modal. Names such as
    // "up" can also occur in descriptions and in the view behind it.
    let (area, _) = app.hits.modal.unwrap();
    let width = usize::from((area.width - 4) / 2);
    let first = usize::from(area.x + 1);
    let fields: Vec<String> = screen
        .lines()
        .skip(usize::from(area.y + 1))
        .take(usize::from(area.height - 2))
        .flat_map(|row| {
            [first, first + width + 2].map(|x| row.chars().skip(x).take(width).collect())
        })
        .collect();
    for (_, name) in crate::keymap::ACTIONS.iter() {
        assert!(
            fields
                .iter()
                .any(|field| field.split_whitespace().last() == Some(*name)),
            "action {name} missing:\n{screen}"
        );
    }
    assert!(screen.contains("ctrl-c"), "screen:\n{screen}");
    assert!(screen.contains("[keybindings]"), "screen:\n{screen}");
    // Esc closes the overlay without quitting the app.
    assert!(!app.handle_key(KeyEvent::from(KeyCode::Esc)));
    assert!(!app.help.open);
    // A remap shows up in the table: the overlay reads the live keymap.
    app.keymap = crate::keymap::Keymap::from_config([("refresh", vec!["f5"])], &mut Vec::new());
    press(&mut app, KeyCode::Char('?'));
    let screen = render_sized(&mut app, 90, 45);
    assert!(screen.contains("f5"), "screen:\n{screen}");
    // q inside the overlay still quits.
    assert!(app.handle_key(KeyEvent::from(KeyCode::Char('q'))));
}

#[test]
fn help_scrolls_to_the_last_binding_and_reflows_on_resize() {
    let mut app = fake_app();
    press(&mut app, KeyCode::Char('?'));
    for (width, height) in [(80, 24), (110, 16)] {
        let screen = render_sized(&mut app, width, height);
        assert!(screen.contains("↑↓ scroll"), "{screen}");
        assert!(!screen.contains("prev_preset"), "{screen}");
        for _ in 0..6 {
            press(&mut app, KeyCode::PageDown);
        }
        let bottom = render_sized(&mut app, width, height);
        assert!(
            bottom.contains("extended_hours") && bottom.contains("prev_preset"),
            "{bottom}"
        );
        assert!(app.help.scroll > 0);
        let wide = render_sized(&mut app, 110, 32);
        assert_eq!(app.help.scroll, 0);
        assert!(!wide.contains("↑↓ scroll"));
    }
}

#[test]
fn help_keeps_long_remaps_and_their_config_names_readable() {
    let mut app = fake_app();
    let mut warnings = Vec::new();
    app.keymap = crate::keymap::Keymap::from_config(
        [(
            "toggle_mouse",
            vec![
                "ctrl-alt-f10",
                "shift-up",
                "space",
                "ctrl-alt-f11",
                "ctrl-alt-f12",
            ],
        )],
        &mut warnings,
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    press(&mut app, KeyCode::Char('?'));
    for width in [44, 80, 110] {
        let screen = render_sized(&mut app, width, 32);
        for label in [
            "ctrl-alt-f10",
            "shift-↑",
            "space",
            "ctrl-alt-f11",
            "ctrl-alt-f12",
        ] {
            assert!(screen.contains(label), "{width}: {label} missing\n{screen}");
        }
        assert!(screen.contains("toggle_mouse"), "{screen}");
    }
}

/// Split embeds the news strip, but j/k must keep driving the watchlist
/// selection and must never page the feed (budget guard).
#[test]
fn split_j_moves_watchlist_not_articles() {
    let (mut app, mut cmds) = empty_app_with_cmds(vec!["AAPL".into(), "MSFT".into()]);
    app.view_idx = ui::view_index(ui::ViewId::Split);
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(
            vec![article("Apple beats expectations", "AAPL", 9, "positive")],
            None,
            Some("cur1".into()),
        ),
    );
    press(&mut app, KeyCode::Char('j'));
    assert_eq!(app.selected, 1, "j did not move the watchlist selection");
    assert_eq!(app.news_selected, 0, "j leaked into the article list");
    assert!(cmds.try_recv().is_err(), "split view paged the feed");
}

#[test]
fn missing_data_renders_placeholders() {
    let mut app = empty_app(vec!["AAPL".into()]);
    app.errors.insert("AAPL".into(), "boom".into());
    for view_idx in 0..ui::VIEWS.len() {
        app.view_idx = view_idx;
        let screen = render(&mut app); // must not panic
        assert!(!screen.is_empty(), "view {view_idx} rendered nothing");
    }
}

#[test]
fn news_view_lists_articles_and_sentiment() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::News);
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(
            vec![
                article("Apple beats expectations", "AAPL", 9, "positive"),
                article("Supplier note weighs on outlook", "AAPL", 6, "negative"),
            ],
            Some(FeedPayload::Sentiment(SentimentSummary {
                days: 7,
                total: 20,
                bullish: 12,
                neutral: 5,
                bearish: 3,
            })),
            None,
        ),
    );
    let screen = render(&mut app);
    assert!(screen.contains("News  f  AAPL"), "screen:\n{screen}");
    assert!(
        screen.contains("Apple beats expectations"),
        "screen:\n{screen}"
    );
    assert!(screen.contains("12 bullish"), "screen:\n{screen}");
    assert!(screen.contains("▲"), "sentiment glyph missing:\n{screen}");
    // detail pane shows the selected article's summary and the AI meta calls
    assert!(
        screen.contains("Summary of Apple beats expectations"),
        "screen:\n{screen}"
    );
    assert!(
        screen.contains("nov 7"),
        "novelty missing from meta:\n{screen}"
    );
    assert!(
        screen.contains("AI impact ▲ positive") && screen.contains("confidence"),
        "sentiment/confidence missing:\n{screen}"
    );
    assert!(
        screen.contains("actionability high"),
        "actionability missing:\n{screen}"
    );
}

#[test]
fn news_view_without_key_shows_hint() {
    let mut app = fake_app();
    app.alphai_enabled = false;
    app.view_idx = ui::view_index(ui::ViewId::News);
    let screen = render(&mut app);
    assert!(screen.contains("alphai.io"), "screen:\n{screen}");
    assert!(screen.contains("free API key"), "screen:\n{screen}");
}

#[test]
fn news_view_shows_error_state() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::News);
    app.alphai_errors
        .insert("AAPL".into(), "invalid AlphAI API key".into());
    let screen = render(&mut app);
    assert!(
        screen.contains("invalid AlphAI API key"),
        "screen:\n{screen}"
    );
    assert!(screen.contains("press r to retry"), "screen:\n{screen}");
}

#[test]
fn insider_view_shows_summary_and_filings() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Insider);
    let trades: InsiderTrades = serde_json::from_str(
        r#"{
          "ticker": "AAPL",
          "summary": {
            "last_12m": { "buy_count": 2, "sell_count": 12,
                          "buy_value_usd": "1240000.00", "sell_value_usd": "224580213.05",
                          "unique_insiders": 6, "pct_10b5_1": 85 },
            "top_insiders": [{"name": "COOK TIMOTHY", "title": "CEO", "event_count": 3, "net_value_usd": "-50300000.00"}]
          }
        }"#,
    )
    .unwrap();
    app.feeds.insert(
        alphai::insider_key("AAPL"),
        FeedBundle::new(
            vec![filing("Apple insider sold $12.5M of stock", "direct")],
            Some(FeedPayload::Insider(Box::new(trades))),
            None,
        ),
    );
    let screen = render(&mut app);
    assert!(screen.contains("Insider · AAPL"), "screen:\n{screen}");
    assert!(screen.contains("14 events"), "screen:\n{screen}");
    assert!(screen.contains("$224.6M"), "screen:\n{screen}");
    assert!(screen.contains("85% under 10b5-1"), "screen:\n{screen}");
    assert!(screen.contains("6 insiders"), "screen:\n{screen}");
    assert!(screen.contains("COOK TIMOTHY"), "screen:\n{screen}");
    assert!(screen.contains("×3"), "event count missing:\n{screen}");
    // A legacy filing still derives the transaction side from its headline.
    assert!(screen.contains("SELL"), "screen:\n{screen}");
    assert!(screen.contains("Apple insider sold"), "screen:\n{screen}");
    // Every filing shows by default: no size filter to name.
    assert!(!screen.contains("score 1+"), "screen:\n{screen}");
    app.insider_min_score = 4;
    let screen = render(&mut app);
    assert!(
        screen.contains("score 4+"),
        "size filter missing from the title:\n{screen}"
    );
}

/// A filing with the structured `insider` block: side/value/plan render from
/// it, and the block beats the title wording (a code D "sold to issuer" row
/// must stay neutral even though the title says "sold").
#[test]
fn insider_structured_block_drives_row_and_card() {
    fn with_block(title: &str, side: &str, value: Option<&str>, plan: bool) -> Article {
        let value_json = value.map_or("null".to_string(), |v| format!("\"{v}\""));
        serde_json::from_str(&format!(
            r#"{{
              "original": {{"title": "{title}", "time_published": "2026-07-10T12:00:00Z",
                            "ownership_form": "direct"}},
              "enrichment": {{"category": "insider", "tickers": ["AAPL"], "relevance_score": 7}},
              "insider": {{
                "side": "{side}", "transaction_code": "S",
                "shares": "25000.0000", "avg_price_usd": "187.3200",
                "total_value_usd": {value_json}, "is_10b5_1": {plan},
                "insider_name": "STEVENS MARK A", "insider_title": "Director",
                "is_officer": false, "is_director": true,
                "is_ten_percent_owner": false, "transaction_date": "2026-07-09"
              }}
            }}"#
        ))
        .unwrap()
    }
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Insider);
    app.feeds.insert(
        alphai::insider_key("AAPL"),
        FeedBundle::new(
            vec![
                with_block("X sold $4.7M of stock", "sell", Some("4683000.00"), true),
                // Code D: shares sold BACK TO THE ISSUER; side "other" must
                // not fall back to the "sold" keyword in the title.
                with_block(
                    "Y sold $1.0M of stock to the issuer",
                    "other",
                    Some("1000000.00"),
                    false,
                ),
            ],
            None,
            None,
        ),
    );
    let screen = render(&mut app);
    assert!(screen.contains("$4.7M"), "value column missing:\n{screen}");
    assert!(
        screen.contains("SELL") && screen.contains("plan"),
        "sell side + plan flag missing:\n{screen}"
    );
    assert!(
        screen.contains("OTHER"),
        "structured \"other\" not neutral:\n{screen}"
    );
    // The detail meta carries the structured trade.
    assert!(
        screen.contains("SELL $4.7M"),
        "meta trade missing:\n{screen}"
    );
    assert!(
        screen.contains("10b5-1 plan"),
        "meta plan flag missing:\n{screen}"
    );
    // The card column beside the list shows the full structured trade.
    assert!(
        screen.contains("25,000 sh @ $187.32 (code S)"),
        "card:\n{screen}"
    );
    assert!(
        screen.contains("STEVENS MARK A (Director)"),
        "card:\n{screen}"
    );
    assert!(screen.contains("2026-07-09"), "card:\n{screen}");

    // v hides the column and brings it back; the list takes the width.
    press(&mut app, KeyCode::Char('v'));
    assert!(!app.insider_card && !app.article_overlay.open);
    let list = render(&mut app);
    assert!(
        !list.contains(" card · pgup"),
        "column still shown:\n{list}"
    );
    press(&mut app, KeyCode::Char('v'));
    assert!(app.insider_card);

    // Too narrow for the column: the short detail pane under the list, and
    // v opens the fullscreen card with the same trade.
    let narrow = render_sized(&mut app, 80, 30);
    assert!(
        !narrow.contains(" card · pgup"),
        "column on a narrow terminal:\n{narrow}"
    );
    press(&mut app, KeyCode::Char('v'));
    assert!(app.article_overlay.open);
    let card = render_sized(&mut app, 80, 30);
    assert!(card.contains("STEVENS MARK A (Director)"), "card:\n{card}");
}

/// An Insider bundle with the trades chart payload, its events placed
/// relative to today so the trailing windows always cover them.
fn insider_app_with_chart() -> App {
    use chrono::{Datelike, Days, Utc};

    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Insider);
    let today = Utc::now().date_naive();
    let day = |ago: u64| (today - Days::new(ago)).format("%Y-%m-%d").to_string();
    let monday = |ago: u64| {
        let d = today - Days::new(ago);
        (d - Days::new(u64::from(d.weekday().num_days_from_monday())))
            .format("%Y-%m-%d")
            .to_string()
    };
    let trades: InsiderTrades = serde_json::from_str(&format!(
        r#"{{
          "summary": {{ "last_12m": {{ "buy_count": 1, "sell_count": 2,
                        "buy_value_usd": "500000", "sell_value_usd": "10886021",
                        "unique_insiders": 2, "pct_10b5_1": 33 }} }},
          "series_weekly": [
            {{ "week_start": "{w1}", "buy_count": 0, "sell_count": 1,
               "buy_value_usd": "0", "sell_value_usd": "9886021" }},
            {{ "week_start": "{w2}", "buy_count": 1, "sell_count": 1,
               "buy_value_usd": "500000", "sell_value_usd": "1000000" }}
          ],
          "chart_events": [
            {{ "side": "sell", "transaction_code": "S", "total_value_usd": "9886021.65",
               "tranche_count": 8, "stake_change_pct": "-100.0", "is_10b5_1": true,
               "insider_name": "A", "transaction_date": "{e1}", "news_uid": "uid-1" }},
            {{ "side": "sell", "transaction_code": "D", "total_value_usd": "1000000",
               "insider_name": "B", "transaction_date": "{e2}" }},
            {{ "side": "buy", "transaction_code": "P", "total_value_usd": "500000",
               "insider_name": "C", "transaction_date": "{e2}" }}
          ]
        }}"#,
        w1 = monday(5),
        w2 = monday(12),
        e1 = day(5),
        e2 = day(12),
    ))
    .unwrap();
    let mut sold = filing("Apple insider sold $9.9M of stock", "direct");
    sold.original.uid = "uid-1".into();
    app.feeds.insert(
        alphai::insider_key("AAPL"),
        FeedBundle::new(
            vec![sold],
            Some(FeedPayload::Insider(Box::new(trades))),
            None,
        ),
    );
    app
}

/// The chart panel: log scatter of the window's events over the weekly
/// bars, joined to the list by uid, cycled off and back by g.
#[test]
fn insider_chart_panel_draws_and_cycles() {
    let mut app = insider_app_with_chart();
    let screen = render(&mut app);
    assert!(
        screen.contains("Form 4  g  3m 12m off"),
        "panel title missing:\n{screen}"
    );
    // Window totals in the title: both sides priced.
    assert!(screen.contains("▼ $10.9M"), "sell total missing:\n{screen}");
    assert!(screen.contains("▲ $500.0K"), "buy total missing:\n{screen}");
    assert!(
        screen.contains("3 events"),
        "event count missing:\n{screen}"
    );
    // The three mark shapes: filled sell, sale-to-issuer, filled buy.
    assert!(
        screen.contains("◇"),
        "sale-to-issuer mark missing:\n{screen}"
    );
    // Log decade labels from $100K up to $10M.
    assert!(screen.contains("$10M"), "decade label missing:\n{screen}");
    assert!(screen.contains("$100K"), "decade label missing:\n{screen}");
    assert!(
        screen.contains("▲ buy  ▼ plan sale  ◇ to issuer"),
        "legend missing:\n{screen}"
    );
    // Weekly bars: two-sided window renders block glyphs under the scatter.
    assert!(has_candles(&screen), "weekly bars missing:\n{screen}");
    // The selected filing's extras join the detail pane by uid.
    assert!(
        screen.contains("stake -100.0%"),
        "stake extra missing:\n{screen}"
    );
    assert!(
        screen.contains("8 tranches"),
        "tranche extra missing:\n{screen}"
    );

    // g cycles 3m -> 12m -> off -> 3m; the panel yields its rows when off.
    press(&mut app, KeyCode::Char('g'));
    assert_eq!(app.insider_chart, crate::app::InsiderChartWindow::M12);
    assert!(render(&mut app).contains("Form 4  g  3m 12m off"));
    press(&mut app, KeyCode::Char('g'));
    let screen = render(&mut app);
    assert!(
        !screen.contains("Form 4 ·"),
        "panel must hide when off:\n{screen}"
    );
    press(&mut app, KeyCode::Char('g'));
    assert_eq!(app.insider_chart, crate::app::InsiderChartWindow::M3);
    assert!(render(&mut app).contains("Form 4  g  3m 12m off"));
}

/// Rows are scarce before they are gone: the weekly bars drop first, the
/// whole panel only when the list would starve.
#[test]
fn insider_chart_degrades_bars_then_panel() {
    let mut app = insider_app_with_chart();
    // 24-row terminal: the panel fits only without its bars.
    let screen = render_sized(&mut app, 100, 24);
    assert!(
        screen.contains("Form 4  g  3m 12m off"),
        "short panel missing:\n{screen}"
    );
    assert!(
        !has_candles(&screen),
        "bars must drop on short terminals:\n{screen}"
    );
    // 20 rows: the panel is gone, the list and detail stay.
    let screen = render_sized(&mut app, 100, 20);
    assert!(!screen.contains("Form 4 ·"), "panel must yield:\n{screen}");
    assert!(
        screen.contains("Apple insider sold"),
        "list lost:\n{screen}"
    );
}

/// +/- on the Insider view adjust the insider filter only, and the refetch
/// carries the new min_relevance (the news filter stays untouched).
#[test]
fn insider_score_keys_adjust_own_filter() {
    let (mut app, mut cmds) = empty_app_with_cmds(vec!["AAPL".into()]);
    cache_empty_calendar(&mut app);
    app.view_idx = ui::view_index(ui::ViewId::Insider);
    let mut bundle = FeedBundle::new(
        vec![filing("Apple insider sold $12.5M of stock", "direct")],
        None,
        None,
    );
    bundle.min_score = Some(app.insider_min_score);
    app.feeds.insert(alphai::insider_key("AAPL"), bundle);
    app.ensure_alphai_data();
    assert!(cmds.try_recv().is_err(), "matching filter refetched");

    let news_before = app.news_min_score;
    let before = app.insider_min_score;
    press(&mut app, KeyCode::Char('+'));
    assert_eq!(app.insider_min_score, before + 1);
    assert_eq!(
        app.news_min_score, news_before,
        "+ leaked into the news filter"
    );
    app.ensure_alphai_data();
    match cmds.try_recv() {
        Ok(alphai::Cmd::FetchInsider {
            symbol,
            cursor,
            min_relevance,
            ..
        }) => {
            assert_eq!(symbol, "AAPL");
            assert_eq!(cursor, None);
            assert_eq!(min_relevance, Some(before + 1));
        }
        other => panic!("expected a filtered insider fetch, got {:?}", other.is_ok()),
    }
}

#[test]
fn news_scope_cycles_and_relabels() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::News);
    assert_eq!(app.news_cache_key(), "AAPL");
    press(&mut app, KeyCode::Char('f'));
    assert_eq!(app.news_scope, NewsScope::Events);
    assert_eq!(app.news_cache_key(), "ev:AAPL");
    assert!(render(&mut app).contains("AAPL events market"));
    press(&mut app, KeyCode::Char('f'));
    assert_eq!(app.news_scope, NewsScope::Market);
    assert_eq!(app.news_cache_key(), "*");
    assert!(render(&mut app).contains(" market "));
    press(&mut app, KeyCode::Char('f'));
    assert_eq!(app.news_scope, NewsScope::Trending);
    assert_eq!(app.news_cache_key(), TRENDING_KEY);
    assert!(render(&mut app).contains(" trending "));
    press(&mut app, KeyCode::Char('f'));
    assert_eq!(app.news_cache_key(), "AAPL");
}

#[test]
fn market_scope_shows_tickers_and_sources_count() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::News);
    app.news_scope = NewsScope::Market;
    app.feeds.insert(
        "*".into(),
        FeedBundle::new(
            vec![market_article("Fed minutes move futures", 7)],
            None,
            None,
        ),
    );
    let screen = render(&mut app);
    assert!(
        screen.contains("AAPL,MSFT"),
        "ticker cell missing:\n{screen}"
    );
    assert!(screen.contains("×7"), "outlet count missing:\n{screen}");
    assert!(
        screen.contains("reprints collapsed"),
        "head line missing:\n{screen}"
    );
}

#[test]
fn trending_view_lists_articles() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::News);
    app.news_scope = NewsScope::Trending;
    app.feeds.insert(
        TRENDING_KEY.into(),
        FeedBundle::new(
            vec![market_article("Chip stocks rally on export news", 5)],
            None,
            None,
        ),
    );
    let screen = render(&mut app);
    assert!(screen.contains(" trending "), "screen:\n{screen}");
    assert!(
        screen.contains("top 10 of the last 48h"),
        "screen:\n{screen}"
    );
    assert!(screen.contains("Chip stocks rally"), "screen:\n{screen}");
    assert!(screen.contains("×5"), "outlet count missing:\n{screen}");
}

#[test]
fn article_overlay_opens_scrolls_and_closes() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::News);
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(
            vec![article("Apple beats expectations", "AAPL", 9, "positive")],
            None,
            None,
        ),
    );
    press(&mut app, KeyCode::Char('v'));
    assert!(app.article_overlay.open);
    let screen = render(&mut app);
    assert!(screen.contains("Article"), "overlay missing:\n{screen}");
    assert!(
        screen.contains("Price outlook: +2-4% near term"),
        "impact missing:\n{screen}"
    );
    assert!(screen.contains("Trading value"), "screen:\n{screen}");
    assert!(
        screen.contains("contrarian: Priced in already."),
        "screen:\n{screen}"
    );
    assert!(
        screen.contains("entities: Acme (company)"),
        "screen:\n{screen}"
    );
    press(&mut app, KeyCode::Char('j'));
    assert_eq!(app.article_overlay.scroll, 1);
    render(&mut app); // must not panic; the render pass clamps the scroll
    press(&mut app, KeyCode::Esc);
    assert!(!app.article_overlay.open);
    // The card pane still shows the article; only the modal frame must go.
    assert!(
        !render(&mut app).contains(" Article "),
        "overlay did not close"
    );
}

#[test]
fn overlay_steals_nav_keys() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::News);
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(
            vec![
                article("First", "AAPL", 9, "positive"),
                article("Second", "AAPL", 8, "positive"),
            ],
            None,
            None,
        ),
    );
    press(&mut app, KeyCode::Char('v'));
    press(&mut app, KeyCode::Char('j'));
    press(&mut app, KeyCode::Char('l'));
    assert_eq!(app.news_selected, 0, "overlay leaked j to the article list");
    assert_eq!(app.selected, 0, "overlay leaked l to the ticker list");
}

#[test]
fn overlay_works_from_insider_view() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Insider);
    app.feeds.insert(
        alphai::insider_key("AAPL"),
        FeedBundle::new(
            vec![filing("Officer bought 10,000 shares", "indirect")],
            None,
            None,
        ),
    );
    press(&mut app, KeyCode::Char('v'));
    assert!(app.article_overlay.open);
    let screen = render(&mut app);
    assert!(
        screen.contains("Officer bought 10,000 shares"),
        "screen:\n{screen}"
    );
    assert!(
        screen.contains("Summary of Officer bought"),
        "screen:\n{screen}"
    );
}

#[test]
fn overlay_noop_when_no_articles() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::News);
    press(&mut app, KeyCode::Char('v'));
    assert!(
        !app.article_overlay.open,
        "overlay opened with nothing to show"
    );
}

#[test]
fn news_card_pane_shown_by_default() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::News);
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(
            vec![article("Apple beats expectations", "AAPL", 9, "positive")],
            None,
            None,
        ),
    );
    let screen = render(&mut app);
    // The full AI card sits next to the list without opening the overlay.
    assert!(
        screen.contains(" card  pgup/pgdn  scroll"),
        "card pane missing:\n{screen}"
    );
    assert!(
        screen.contains("Trading value"),
        "card content missing:\n{screen}"
    );
    press(&mut app, KeyCode::PageDown);
    let screen = render(&mut app);
    assert!(
        screen.contains("contrarian: Priced in already."),
        "screen:\n{screen}"
    );
}

#[test]
fn x_cycles_news_layout() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::News);
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(
            vec![article("Apple beats expectations", "AAPL", 9, "positive")],
            None,
            None,
        ),
    );
    // The chart layout is the default.
    assert_eq!(app.news_layout, NewsLayout::Chart);
    // Wide enough: the ticker's chart sits over the list, the card beside.
    let screen = render_sized(&mut app, 140, 40);
    assert!(screen.contains("╭ AAPL"), "chart missing:\n{screen}");
    assert!(
        screen.contains(" card  pgup/pgdn  scroll"),
        "card missing:\n{screen}"
    );
    // Too narrow for three panes: it reads as Side, card and all.
    let screen = render_sized(&mut app, 110, 40);
    assert!(!screen.contains("╭ AAPL"), "chart squeezed in:\n{screen}");
    assert!(
        screen.contains(" card  pgup/pgdn  scroll"),
        "card missing:\n{screen}"
    );
    // A market-wide feed has no one chart to belong to.
    app.news_scope = NewsScope::Market;
    app.feeds.insert(
        alphai::MARKET_KEY.into(),
        FeedBundle::new(
            vec![article("Stocks drift", "SPY", 8, "neutral")],
            None,
            None,
        ),
    );
    let screen = render_sized(&mut app, 140, 40);
    assert!(
        !screen.contains("╭ AAPL"),
        "chart in market scope:\n{screen}"
    );
    app.news_scope = NewsScope::Ticker;
    press(&mut app, KeyCode::Char('x'));
    assert_eq!(app.news_layout, NewsLayout::Stacked);
    let screen = render(&mut app);
    assert!(
        screen.contains(" card  pgup/pgdn  scroll"),
        "card pane missing in stacked:\n{screen}"
    );
    press(&mut app, KeyCode::Char('x'));
    assert_eq!(app.news_layout, NewsLayout::Side);
    press(&mut app, KeyCode::Char('x'));
    assert_eq!(app.news_layout, NewsLayout::Chart);
}

/// A scored row with a uid and a publication time, for the chart marks.
fn marked_article(uid: &str, title: &str, score: i64, published: &str) -> Article {
    serde_json::from_str(&format!(
        r#"{{"original": {{"uid": "{uid}", "title": "{title}", "time_published": "{published}"}},
             "enrichment": {{"tickers": ["AAPL"], "relevance_score": {score}}}}}"#
    ))
    .unwrap()
}

/// Cells of the rendered screen drawn inverted with one of the mark glyphs.
fn inverted_marks(app: &mut App, width: u16, height: u16) -> usize {
    use ratatui::style::Modifier;
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|f| ui::draw(f, app)).unwrap();
    let buffer = terminal.backend().buffer().clone();
    buffer
        .content()
        .iter()
        .filter(|c| {
            c.modifier.contains(Modifier::REVERSED) && ["▲", "▼", "◆"].contains(&c.symbol())
        })
        .count()
}

/// In the chart layout the article open in the card is the mark that
/// stands out, even against a higher-scoring story in the same candle, and
/// the chart's border names it. The plain Chart view keeps plain marks.
#[test]
fn chart_layout_marks_the_selected_article() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::News);
    app.news_layout = NewsLayout::Chart;
    // Both inside the 26th of fake_app's five-minute candles.
    let at = "2023-11-15T00:18:30Z";
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(
            vec![
                marked_article("big", "Big story", 9, at),
                marked_article("small", "Small story", 6, at),
            ],
            None,
            None,
        ),
    );
    app.news_selected = 1;
    assert_eq!(app.chart_focus("AAPL").as_deref(), Some("small"));
    assert_eq!(inverted_marks(&mut app, 140, 40), 1);
    let screen = render_sized(&mut app, 140, 40);
    assert!(
        screen.contains("· Small story"),
        "border names another story:\n{screen}"
    );

    // Another ticker's chart, or another view, has nothing in focus.
    assert_eq!(app.chart_focus("MSFT"), None);
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    assert_eq!(app.chart_focus("AAPL"), None);
    assert_eq!(inverted_marks(&mut app, 140, 40), 0);
}

/// v in the chart layout reads the card in place: the chart stays, the
/// card takes the list's room, and nothing is drawn over the screen. Where
/// the chart layout does not fit, v opens the fullscreen card as before.
#[test]
fn v_in_the_chart_layout_reads_under_the_chart() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::News);
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(
            vec![article("Apple beats expectations", "AAPL", 9, "positive")],
            None,
            None,
        ),
    );
    assert_eq!(app.news_layout, NewsLayout::Chart);
    press(&mut app, KeyCode::Char('v'));
    assert!(app.article_overlay.open);
    let screen = render_sized(&mut app, 140, 40);
    assert!(screen.contains("╭ AAPL"), "chart gone:\n{screen}");
    assert!(
        screen.contains(" article  ↑↓  scroll"),
        "card not in place:\n{screen}"
    );
    assert!(!screen.contains(" Article "), "modal drawn too:\n{screen}");
    assert!(
        !screen.contains("News  f  AAPL"),
        "list still shown:\n{screen}"
    );
    // Scrolling and closing are the overlay's own keys.
    press(&mut app, KeyCode::Down);
    assert_eq!(app.news_selected, 0, "the list must not move while reading");
    press(&mut app, KeyCode::Char('v'));
    assert!(!app.article_overlay.open);

    // Too narrow for the chart layout: the fullscreen card.
    press(&mut app, KeyCode::Char('v'));
    let screen = render_sized(&mut app, 110, 40);
    assert!(screen.contains(" Article "), "no modal:\n{screen}");
}

/// A head refetch that slips a new story into the top row keeps the
/// article being read under the cursor, card scroll included.
#[test]
fn head_refetch_keeps_the_article_under_the_cursor() {
    let mut app = empty_app(vec!["AAPL".into()]);
    app.view_idx = ui::view_index(ui::ViewId::News);
    head_fetch(
        &mut app,
        "AAPL",
        vec![uid_article("a", "Read me")],
        Some(crate::config::DEFAULT_NEWS_MIN_SCORE),
    );
    app.card_scroll = 4;
    head_fetch(
        &mut app,
        "AAPL",
        vec![uid_article("new", "Breaking"), uid_article("a", "Read me")],
        Some(crate::config::DEFAULT_NEWS_MIN_SCORE),
    );
    assert_eq!(app.news_selected, 1);
    assert_eq!(app.card_scroll, 4);
    // Gone from the new page: the row index stays (the list clamps it on
    // the next frame) and the card starts over.
    head_fetch(
        &mut app,
        "AAPL",
        vec![uid_article("x", "Other")],
        Some(crate::config::DEFAULT_NEWS_MIN_SCORE),
    );
    assert_eq!(app.news_selected, 1);
    assert_eq!(app.card_scroll, 0);
}

/// +/- move the score filter; the cached bundle's recorded filter stops
/// matching, so the next ensure pass refetches page 1 with the new value,
/// without waiting for the top row (a filter change is an explicit ask).
#[test]
fn score_keys_adjust_filter_and_refetch() {
    let (mut app, mut cmds) = empty_app_with_cmds(vec!["AAPL".into()]);
    cache_empty_calendar(&mut app);
    app.view_idx = ui::view_index(ui::ViewId::News);
    let mut bundle = FeedBundle::new(
        vec![
            article("Apple beats expectations", "AAPL", 9, "positive"),
            article("Supplier note", "AAPL", 8, "negative"),
        ],
        None,
        None,
    );
    bundle.min_score = Some(app.news_min_score);
    app.feeds.insert("AAPL".into(), bundle);
    app.news_selected = 1;
    app.ensure_alphai_data();
    assert!(cmds.try_recv().is_err(), "matching filter refetched");

    // The title advertises the active filter before and after the change.
    assert!(
        render(&mut app).contains("score 5+"),
        "filter missing from the title"
    );
    press(&mut app, KeyCode::Char('+'));
    let raised = crate::config::DEFAULT_NEWS_MIN_SCORE + 1;
    assert_eq!(app.news_min_score, raised);
    assert_eq!(
        app.news_selected, 0,
        "selection not reset on a filter change"
    );
    assert!(render(&mut app).contains(&format!("score {raised}+")));

    app.ensure_alphai_data();
    match cmds.try_recv() {
        Ok(alphai::Cmd::FetchNews {
            symbol,
            cursor,
            min_relevance,
            ..
        }) => {
            assert_eq!(symbol.as_deref(), Some("AAPL"));
            assert_eq!(cursor, None, "filter change must restart from page 1");
            assert_eq!(min_relevance, Some(raised));
        }
        other => panic!("expected a filtered head fetch, got {:?}", other.is_ok()),
    }
    // The second ensure pass is absorbed by the inflight guard.
    app.ensure_alphai_data();
    assert!(
        cmds.try_recv().is_err(),
        "duplicate refetch for one filter change"
    );
}

/// C opens the category picker over a news feed. It edits a draft: nothing
/// is fetched while it is open, Enter applies it, and like the score keys
/// that costs one head refetch of page 1 carrying the new filter.
#[test]
fn category_picker_applies_on_enter_and_refetches() {
    let (mut app, mut cmds) = empty_app_with_cmds(vec!["AAPL".into()]);
    cache_empty_calendar(&mut app);
    app.view_idx = ui::view_index(ui::ViewId::News);
    let mut bundle = FeedBundle::new(
        vec![
            article("Apple beats expectations", "AAPL", 9, "positive"),
            article("Supplier note", "AAPL", 8, "negative"),
        ],
        None,
        None,
    );
    bundle.min_score = Some(app.news_min_score);
    app.feeds.insert("AAPL".into(), bundle);
    app.news_selected = 1;
    app.ensure_alphai_data();
    assert!(cmds.try_recv().is_err(), "matching filter refetched");

    press(&mut app, KeyCode::Char('C'));
    assert!(app.category_picker.open);
    let screen = render(&mut app);
    assert!(
        screen.contains("News categories"),
        "picker missing:\n{screen}"
    );
    // The full name next to the label the list column uses for it.
    assert!(screen.contains("mergers & acquisitions"), "{screen}");
    assert!(screen.contains("m&a"), "{screen}");
    assert!(screen.contains("space toggle"), "{screen}");

    // Corporate actions is the second row.
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Char(' '));
    assert!(
        app.news_categories.is_all(),
        "the draft applied before Enter"
    );
    assert!(render(&mut app).contains("13 of 14 shown"));
    // Even a missing feed waits for the picker to close.
    let parked = app.feeds.remove("AAPL").unwrap();
    app.ensure_alphai_data();
    assert!(cmds.try_recv().is_err(), "fetched with the picker open");
    app.feeds.insert("AAPL".into(), parked);

    press(&mut app, KeyCode::Enter);
    assert!(!app.category_picker.open);
    let corporate = category::find("corporate_actions").unwrap();
    assert!(!app.news_categories.shows(corporate));
    assert_eq!(
        app.news_selected, 0,
        "selection not reset on a filter change"
    );
    let screen = render(&mut app);
    assert!(
        screen.contains("score 5+ · without corporate"),
        "filter missing from the title:\n{screen}"
    );

    app.ensure_alphai_data();
    match cmds.try_recv() {
        Ok(alphai::Cmd::FetchNews {
            symbol,
            cursor,
            categories,
            sort,
            ..
        }) => {
            assert_eq!(symbol.as_deref(), Some("AAPL"));
            assert_eq!(cursor, None, "filter change must restart from page 1");
            assert_eq!(sort, alphai::Sort::Published);
            assert_eq!(
                categories.param(),
                Some(("exclude_categories", "corporate_actions".to_string()))
            );
        }
        other => panic!("expected a filtered head fetch, got {:?}", other.is_ok()),
    }
    app.ensure_alphai_data();
    assert!(
        cmds.try_recv().is_err(),
        "duplicate refetch for one filter change"
    );
}

/// The picker's own keys: o keeps only the row under the cursor, a brings
/// every category back, the last one shown cannot be hidden, Esc throws
/// the draft away, and C applies it like Enter does.
#[test]
fn category_picker_keys() {
    let mut app = empty_app(vec!["AAPL".into()]);
    app.view_idx = ui::view_index(ui::ViewId::News);
    press(&mut app, KeyCode::Char('C'));
    press(&mut app, KeyCode::Char('o'));
    assert_eq!(app.category_picker.draft, Categories::only([0]));
    press(&mut app, KeyCode::Char(' '));
    assert!(
        app.category_picker.draft.shows(0),
        "the last shown category was hidden"
    );
    press(&mut app, KeyCode::Char('a'));
    assert!(app.category_picker.draft.is_all());
    for _ in 0..30 {
        press(&mut app, KeyCode::Down);
    }
    assert_eq!(app.category_picker.cursor, category::ALL.len() - 1);
    press(&mut app, KeyCode::Char('o'));
    press(&mut app, KeyCode::Esc);
    assert!(!app.category_picker.open);
    assert!(app.news_categories.is_all(), "Esc applied the draft");

    press(&mut app, KeyCode::Char('C'));
    assert_eq!(
        app.category_picker.cursor, 0,
        "the picker reopened mid-list"
    );
    press(&mut app, KeyCode::Char('o'));
    press(&mut app, KeyCode::Char('C'));
    assert!(!app.category_picker.open);
    assert_eq!(app.news_categories, Categories::only([0]));
    assert!(render(&mut app).contains("⇧C  earnings"));
}

/// The insider feed is one category, so C means nothing there.
#[test]
fn category_picker_is_for_news_only() {
    let mut app = empty_app(vec!["AAPL".into()]);
    app.view_idx = ui::view_index(ui::ViewId::Insider);
    press(&mut app, KeyCode::Char('C'));
    assert!(!app.category_picker.open);
    app.view_idx = ui::view_index(ui::ViewId::Split);
    press(&mut app, KeyCode::Char('C'));
    assert!(
        app.category_picker.open,
        "the Split strip is a news feed too"
    );
}

/// The delta poll and a load-more ask for the same categories as the page
/// they extend, or arrivals and older pages would bring the hidden ones back.
#[test]
fn polls_and_pages_carry_the_category_filter() {
    let (mut app, mut cmds) = empty_app_with_cmds(vec!["AAPL".into()]);
    cache_empty_calendar(&mut app);
    app.view_idx = ui::view_index(ui::ViewId::News);
    app.news_categories = Categories::only([category::find("earnings").unwrap()]);
    let mut bundle = FeedBundle::new(
        vec![article("Apple beats expectations", "AAPL", 9, "positive")],
        None,
        Some("c1".into()),
    );
    bundle.min_score = Some(app.news_min_score);
    bundle.categories = app.news_categories;
    bundle.polled = Instant::now() - std::time::Duration::from_secs(600);
    app.feeds.insert("AAPL".into(), bundle);

    app.ensure_alphai_data();
    match cmds.try_recv() {
        Ok(alphai::Cmd::FetchNews {
            sort: alphai::Sort::Ingested,
            categories,
            ..
        }) => assert_eq!(categories, app.news_categories),
        other => panic!("expected a delta poll, got {:?}", other.is_ok()),
    }
    app.apply_alphai(alphai::Event::PollReprime { key: "AAPL".into() });
    press(&mut app, KeyCode::Down);
    match cmds.try_recv() {
        Ok(alphai::Cmd::FetchNews {
            cursor, categories, ..
        }) => {
            assert_eq!(cursor.as_deref(), Some("c1"));
            assert_eq!(categories, app.news_categories);
        }
        other => panic!("expected a page fetch, got {:?}", other.is_ok()),
    }
}

/// Every row names its category, the catch-all included: blank "other"
/// cells made the column look absent on a third of a ticker's feed.
#[test]
fn news_list_names_every_category() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::News);
    let mut other = article("Analyst starts coverage", "AAPL", 8, "positive");
    other.enrichment.category = Some("other".into());
    let mut corporate = article("Board approves buyback", "AAPL", 8, "positive");
    corporate.enrichment.category = Some("corporate_actions".into());
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(vec![other, corporate], None, None),
    );
    let screen = render_sized(&mut app, 140, 30);
    for line in ["other     Analyst starts", "corporate Board approves"] {
        assert!(screen.contains(line), "{line:?} missing:\n{screen}");
    }
}

/// An empty feed names the filters that emptied it and the keys that
/// loosen them.
#[test]
fn empty_feed_names_the_category_filter() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::News);
    app.news_categories = Categories::only([category::find("ipo").unwrap()]);
    let mut bundle = FeedBundle::new(Vec::new(), None, None);
    bundle.categories = app.news_categories;
    app.feeds.insert("AAPL".into(), bundle);
    let screen = render_sized(&mut app, 160, 30);
    assert!(
        screen.contains("with score 5+ · ipo (- lowers the score, C changes the categories)"),
        "{screen}"
    );
}

#[test]
fn score_filter_clamps_at_bounds() {
    let mut app = empty_app(vec!["AAPL".into()]);
    app.view_idx = ui::view_index(ui::ViewId::News);
    app.news_min_score = 10;
    press(&mut app, KeyCode::Char('+'));
    assert_eq!(app.news_min_score, 10);
    app.news_min_score = 1;
    press(&mut app, KeyCode::Char('-'));
    assert_eq!(app.news_min_score, 1);
    // Outside a news-feed view the keys are inert.
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    press(&mut app, KeyCode::Char('+'));
    assert_eq!(app.news_min_score, 1);
}

/// Below the width floor the side layout hands the whole width to the list;
/// the embedded card pane disappears but v still opens the fullscreen card.
#[test]
fn narrow_news_view_hides_side_card() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::News);
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(
            vec![article("Apple beats expectations", "AAPL", 9, "positive")],
            None,
            None,
        ),
    );
    // The pane title carries "pgup/pgdn  scroll"; the footer's "v card" hint
    // stays in both sizes, so it cannot be the needle.
    let wide = render_sized(&mut app, 100, 30);
    assert!(
        wide.contains("pgup/pgdn  scroll"),
        "card pane missing at 100 cols:\n{wide}"
    );
    let narrow = render_sized(&mut app, 80, 30);
    assert!(
        !narrow.contains("pgup/pgdn  scroll"),
        "card pane still there at 80 cols:\n{narrow}"
    );
    assert!(
        narrow.contains("Apple beats expectations"),
        "list missing:\n{narrow}"
    );
    press(&mut app, KeyCode::Char('v'));
    let overlay = render_sized(&mut app, 80, 30);
    assert!(
        overlay.contains(" Article "),
        "v overlay unavailable when narrow:\n{overlay}"
    );
}

/// Ages under 15 minutes count as breaking (they render in the accent
/// color); unparsable timestamps never do.
#[test]
fn article_freshness_window() {
    use chrono::{Duration, Utc};
    let mut a = article("Fresh", "AAPL", 9, "positive");
    let now = Utc::now();
    a.original.time_published = (now - Duration::minutes(5)).to_rfc3339();
    assert!(ui::news::is_fresh(&a, now));
    a.original.time_published = (now - Duration::minutes(30)).to_rfc3339();
    assert!(!ui::news::is_fresh(&a, now));
    a.original.time_published = "not-a-date".into();
    assert!(!ui::news::is_fresh(&a, now));
}

#[test]
fn j_at_last_row_requests_next_page() {
    let (mut app, mut cmds) = empty_app_with_cmds(vec!["AAPL".into()]);
    app.view_idx = ui::view_index(ui::ViewId::News);
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(
            vec![article("Apple beats expectations", "AAPL", 9, "positive")],
            None,
            Some("cur1".into()),
        ),
    );
    assert!(
        render(&mut app).contains("↓ load older articles"),
        "load-more hint missing"
    );
    press(&mut app, KeyCode::Char('j'));
    match cmds.try_recv() {
        Ok(alphai::Cmd::FetchNews {
            symbol,
            cursor,
            min_relevance,
            ..
        }) => {
            assert_eq!(symbol.as_deref(), Some("AAPL"));
            assert_eq!(cursor.as_deref(), Some("cur1"));
            assert_eq!(min_relevance, Some(app.news_min_score));
        }
        other => panic!("expected a page fetch, got {:?}", other.is_ok()),
    }
    // While the page is in flight the hint reports progress and a second j
    // must not spend another request.
    assert!(
        render(&mut app).contains("loading…"),
        "no in-flight feedback"
    );
    press(&mut app, KeyCode::Char('j'));
    assert!(cmds.try_recv().is_err(), "duplicate page fetch sent");
}

#[test]
fn insider_j_at_last_row_requests_next_page() {
    let (mut app, mut cmds) = empty_app_with_cmds(vec!["AAPL".into()]);
    app.view_idx = ui::view_index(ui::ViewId::Insider);
    app.feeds.insert(
        alphai::insider_key("AAPL"),
        FeedBundle::new(
            vec![filing("Apple insider sold $12.5M of stock", "direct")],
            None,
            Some("cur9".into()),
        ),
    );
    press(&mut app, KeyCode::Char('j'));
    match cmds.try_recv() {
        Ok(alphai::Cmd::FetchInsider {
            symbol,
            cursor,
            min_relevance,
            ..
        }) => {
            assert_eq!(symbol, "AAPL");
            assert_eq!(cursor.as_deref(), Some("cur9"));
            assert_eq!(min_relevance, Some(app.insider_min_score));
        }
        other => panic!("expected an insider page fetch, got {:?}", other.is_ok()),
    }
}

/// A minimal row with a uid, as every real API article carries one (the
/// richer `article` fixture leaves it empty, staying invisible to the
/// unseen-marker tracking).
fn uid_article(uid: &str, title: &str) -> Article {
    serde_json::from_str(&format!(
        r#"{{"original": {{"uid": "{uid}", "title": "{title}"}}}}"#
    ))
    .unwrap()
}

/// A head (non-append) news fetch for `key`, as the AlphAI task delivers it.
fn head_fetch(app: &mut App, key: &str, articles: Vec<Article>, min_relevance: Option<u8>) {
    app.apply_alphai(alphai::Event::Feed {
        key: key.into(),
        articles,
        side: None,
        next_cursor: None,
        mode: alphai::FeedMode::Replace,
        min_relevance,
        categories: Default::default(),
        decision: None,
    });
}

#[test]
fn page_append_extends_list_and_dedupes() {
    let mut app = empty_app(vec!["AAPL".into()]);
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(vec![uid_article("aaa", "First")], None, Some("c1".into())),
    );
    app.apply_alphai(alphai::Event::Feed {
        key: "AAPL".into(),
        articles: vec![
            uid_article("aaa", "First reprint"),
            uid_article("bbb", "Second"),
        ],
        side: None,
        next_cursor: Some("c2".into()),
        mode: alphai::FeedMode::Append,
        min_relevance: Some(crate::config::DEFAULT_NEWS_MIN_SCORE),
        categories: Default::default(),
        decision: None,
    });
    let b = &app.feeds["AAPL"];
    assert_eq!(b.articles.len(), 2, "page boundary duplicate not dropped");
    assert_eq!(b.articles[1].original.title, "Second");
    assert_eq!(b.next_cursor.as_deref(), Some("c2"));
}

/// Rows brought in by a refetch carry the unseen marker until the cursor
/// rests on them; the first fetch of a feed is a baseline and marks nothing.
#[test]
fn refetch_marks_new_rows_until_hovered() {
    let mut app = empty_app(vec!["AAPL".into()]);
    app.view_idx = ui::view_index(ui::ViewId::News);
    head_fetch(
        &mut app,
        "AAPL",
        vec![uid_article("aaa", "First"), uid_article("bbb", "Second")],
        Some(crate::config::DEFAULT_NEWS_MIN_SCORE),
    );
    assert!(
        !app.is_unseen("AAPL", &app.feeds["AAPL"].articles[0]),
        "first fetch marked its own baseline"
    );

    head_fetch(
        &mut app,
        "AAPL",
        vec![
            uid_article("ccc", "Breaking story"),
            uid_article("aaa", "First"),
            uid_article("bbb", "Second"),
        ],
        Some(crate::config::DEFAULT_NEWS_MIN_SCORE),
    );
    assert!(
        app.is_unseen("AAPL", &app.feeds["AAPL"].articles[0]),
        "new row unmarked"
    );
    assert!(
        !app.is_unseen("AAPL", &app.feeds["AAPL"].articles[1]),
        "old row marked"
    );

    // The marker renders while the cursor is parked elsewhere...
    app.news_selected = 1;
    let screen = render(&mut app);
    assert!(
        screen.contains("● Breaking story"),
        "marker missing:\n{screen}"
    );
    // ...and hovering the row retires it.
    app.news_selected = 0;
    let screen = render(&mut app);
    assert!(
        !screen.contains("●"),
        "marker survived the hover:\n{screen}"
    );

    // Manual r drops the bundle but not the seen set: the refetch after it
    // still marks only what is genuinely new.
    press(&mut app, KeyCode::Char('r'));
    head_fetch(
        &mut app,
        "AAPL",
        vec![
            uid_article("ddd", "Newer still"),
            uid_article("ccc", "Breaking story"),
        ],
        Some(crate::config::DEFAULT_NEWS_MIN_SCORE),
    );
    assert!(
        app.is_unseen("AAPL", &app.feeds["AAPL"].articles[0]),
        "post-r new row unmarked"
    );
    assert!(
        !app.is_unseen("AAPL", &app.feeds["AAPL"].articles[1]),
        "post-r hovered row marked"
    );
}

/// Paged-in older rows and a refetch after moving the score filter are the
/// reader asking for more, not news arriving: neither marks.
#[test]
fn pagination_and_filter_moves_never_mark() {
    let mut app = empty_app(vec!["AAPL".into()]);
    app.view_idx = ui::view_index(ui::ViewId::News);
    head_fetch(
        &mut app,
        "AAPL",
        vec![uid_article("aaa", "First")],
        Some(crate::config::DEFAULT_NEWS_MIN_SCORE),
    );
    app.apply_alphai(alphai::Event::Feed {
        key: "AAPL".into(),
        articles: vec![uid_article("old1", "Older story")],
        side: None,
        next_cursor: None,
        mode: alphai::FeedMode::Append,
        min_relevance: Some(crate::config::DEFAULT_NEWS_MIN_SCORE),
        categories: Default::default(),
        decision: None,
    });
    assert!(
        !app.is_unseen("AAPL", &app.feeds["AAPL"].articles[1]),
        "paged-in row marked as new"
    );

    // Loosening the filter reveals lower-scored rows: old news, no markers.
    head_fetch(
        &mut app,
        "AAPL",
        vec![
            uid_article("aaa", "First"),
            uid_article("low", "Low score story"),
        ],
        Some(6),
    );
    assert!(
        !app.is_unseen("AAPL", &app.feeds["AAPL"].articles[1]),
        "filter-revealed row marked as new"
    );

    // So does a different choice of categories.
    app.apply_alphai(alphai::Event::Feed {
        key: "AAPL".into(),
        articles: vec![
            uid_article("aaa", "First"),
            uid_article("geo", "Category-revealed story"),
        ],
        side: None,
        next_cursor: None,
        mode: alphai::FeedMode::Replace,
        min_relevance: Some(6),
        categories: Categories::without([category::find("crypto").unwrap()]),
        decision: None,
    });
    assert!(
        !app.is_unseen("AAPL", &app.feeds["AAPL"].articles[1]),
        "category-revealed row marked as new"
    );
}

/// The Split strip shows the markers but has no cursor, so rendering it
/// never retires them.
#[test]
fn split_strip_shows_markers_without_clearing() {
    let mut app = empty_app(vec!["AAPL".into()]);
    head_fetch(
        &mut app,
        "AAPL",
        vec![uid_article("aaa", "First")],
        Some(crate::config::DEFAULT_NEWS_MIN_SCORE),
    );
    head_fetch(
        &mut app,
        "AAPL",
        vec![
            uid_article("ccc", "Breaking story"),
            uid_article("aaa", "First"),
        ],
        Some(crate::config::DEFAULT_NEWS_MIN_SCORE),
    );
    app.view_idx = ui::view_index(ui::ViewId::Split);
    let screen = render(&mut app);
    assert!(
        screen.contains("● Breaking story"),
        "marker missing:\n{screen}"
    );
    let screen = render(&mut app);
    assert!(
        screen.contains("● Breaking story"),
        "the strip retired a marker:\n{screen}"
    );
}

#[test]
fn archive_gate_shows_upsell_and_stops_paging() {
    let (mut app, mut cmds) = empty_app_with_cmds(vec!["AAPL".into()]);
    app.view_idx = ui::view_index(ui::ViewId::News);
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(
            vec![article("Apple beats expectations", "AAPL", 9, "positive")],
            None,
            Some("cur1".into()),
        ),
    );
    app.apply_alphai(alphai::Event::PageError {
        key: "AAPL".into(),
        error: alphai::ARCHIVE_GATE_MSG.into(),
        gated: true,
    });
    let b = &app.feeds["AAPL"];
    assert!(b.gated);
    assert_eq!(b.next_cursor, None, "gated feed still offers a cursor");
    // The list survives and the hint sells the upgrade instead of an error.
    let screen = render(&mut app);
    assert!(
        screen.contains("Apple beats expectations"),
        "list dropped:\n{screen}"
    );
    assert!(
        screen.contains("archive limit"),
        "upsell missing:\n{screen}"
    );
    press(&mut app, KeyCode::Char('j'));
    assert!(cmds.try_recv().is_err(), "gated feed still paged");
}

/// A uid row with an explicit publication time, for the merge ordering.
fn timed_article(uid: &str, title: &str, published: &str) -> Article {
    serde_json::from_str(&format!(
        r#"{{"original": {{"uid": "{uid}", "title": "{title}", "time_published": "{published}"}}}}"#
    ))
    .unwrap()
}

/// A delta poll's page, as the AlphAI task delivers it.
fn delta_page(app: &mut App, key: &str, articles: Vec<Article>, cursor: &str) {
    app.apply_alphai(alphai::Event::Feed {
        key: key.into(),
        articles,
        side: None,
        next_cursor: Some(cursor.into()),
        mode: alphai::FeedMode::Merge,
        min_relevance: Some(crate::config::DEFAULT_NEWS_MIN_SCORE),
        categories: Default::default(),
        decision: None,
    });
}

/// Arrivals land above the shown feed, newest publication first, and a row
/// the feed already carries is dropped. The paging cursor is untouched: the
/// two cursor families are mutually unreadable and crossing them is a 400.
#[test]
fn delta_merge_prepends_arrivals_and_dedupes() {
    let mut app = empty_app(vec!["AAPL".into()]);
    app.view_idx = ui::view_index(ui::ViewId::News);
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(
            vec![timed_article("aaa", "Shown", "2026-07-10T12:00:00Z")],
            None,
            Some("page1".into()),
        ),
    );
    delta_page(&mut app, "AAPL", vec![], "d1");
    delta_page(
        &mut app,
        "AAPL",
        vec![
            timed_article("aaa", "Shown, reported again", "2026-07-10T12:00:00Z"),
            timed_article("bbb", "Arrived, published earlier", "2026-07-10T11:00:00Z"),
            timed_article("ccc", "Arrived, published later", "2026-07-10T11:30:00Z"),
        ],
        "d2",
    );
    let b = &app.feeds["AAPL"];
    let titles: Vec<&str> = b
        .articles
        .iter()
        .map(|a| a.original.title.as_str())
        .collect();
    assert_eq!(
        titles,
        [
            "Arrived, published later",
            "Arrived, published earlier",
            "Shown"
        ],
        "arrivals must sit on top, newest publication first"
    );
    assert_eq!(b.delta_cursor.as_deref(), Some("d2"));
    assert_eq!(
        b.next_cursor.as_deref(),
        Some("page1"),
        "merge moved the paging cursor"
    );
}

/// The priming poll only parks the polling position, so it is a baseline.
/// Every later poll carries genuine arrivals and marks.
#[test]
fn delta_prime_is_a_baseline_and_later_polls_mark() {
    let mut app = empty_app(vec!["AAPL".into()]);
    app.view_idx = ui::view_index(ui::ViewId::News);
    head_fetch(
        &mut app,
        "AAPL",
        vec![uid_article("aaa", "First")],
        Some(crate::config::DEFAULT_NEWS_MIN_SCORE),
    );
    delta_page(
        &mut app,
        "AAPL",
        vec![uid_article("bbb", "Late arrival")],
        "d1",
    );
    assert!(
        !app.is_unseen("AAPL", &app.feeds["AAPL"].articles[0]),
        "the priming page marked a row as new"
    );
    delta_page(&mut app, "AAPL", vec![uid_article("ccc", "Just in")], "d2");
    assert!(
        app.is_unseen("AAPL", &app.feeds["AAPL"].articles[0]),
        "an arrival is not marked as new"
    );
}

/// The priming page is the newest rows BY ARRIVAL, so its bottom edge sits at
/// a different row than the published page's, and the rows below that edge are
/// old news the head page cut off, not arrivals. They must not be merged: a
/// twelve-day-old article was landing on top of a feed whose newest row was an
/// hour old. Rows above the floor still merge, because an article that reached
/// the feed between the head fetch and the first poll is a real arrival.
#[test]
fn delta_prime_drops_rows_below_the_window() {
    let mut app = empty_app(vec!["AAPL".into()]);
    app.view_idx = ui::view_index(ui::ViewId::News);
    head_fetch(
        &mut app,
        "AAPL",
        vec![
            timed_article("aaa", "Newest shown", "2026-09-08T13:41:00Z"),
            timed_article("bbb", "Oldest shown", "2026-08-27T16:33:00Z"),
        ],
        Some(crate::config::DEFAULT_NEWS_MIN_SCORE),
    );
    delta_page(
        &mut app,
        "AAPL",
        vec![
            timed_article("ccc", "Slow to reach the feed", "2026-08-27T13:39:00Z"),
            timed_article("aaa", "Newest shown", "2026-09-08T13:41:00Z"),
            timed_article(
                "ddd",
                "Arrived since the head fetch",
                "2026-09-08T14:00:00Z",
            ),
        ],
        "d1",
    );
    let titles: Vec<&str> = app.feeds["AAPL"]
        .articles
        .iter()
        .map(|a| a.original.title.as_str())
        .collect();
    assert_eq!(
        titles,
        [
            "Arrived since the head fetch",
            "Newest shown",
            "Oldest shown"
        ],
        "the priming page merged a row from below the window"
    );

    // A later poll knows its rows arrived while the reader watched, so an old
    // publication date is not a reason to hide one: that is what polling by
    // arrival is for.
    delta_page(
        &mut app,
        "AAPL",
        vec![timed_article("eee", "Late but new", "2026-08-20T10:00:00Z")],
        "d2",
    );
    assert_eq!(
        app.feeds["AAPL"].articles[0].original.title, "Late but new",
        "a real arrival below the window was dropped"
    );
    assert!(
        app.is_unseen("AAPL", &app.feeds["AAPL"].articles[0]),
        "an arrival is not marked as new"
    );
}

/// A background merge never changes the row under the cursor: without the
/// shift, `mark_selected_seen` would retire the marker of a row the reader
/// never opened. A merge into a feed that is not on screen moves nothing.
#[test]
fn merge_keeps_the_row_under_the_cursor() {
    let mut app = empty_app(vec!["AAPL".into()]);
    app.view_idx = ui::view_index(ui::ViewId::News);
    head_fetch(
        &mut app,
        "AAPL",
        vec![uid_article("aaa", "First"), uid_article("bbb", "Second")],
        Some(crate::config::DEFAULT_NEWS_MIN_SCORE),
    );
    app.news_selected = 1;
    delta_page(&mut app, "AAPL", vec![], "d1");
    delta_page(
        &mut app,
        "AAPL",
        vec![
            uid_article("ccc", "Arrived"),
            uid_article("ddd", "Also arrived"),
        ],
        "d2",
    );
    assert_eq!(
        app.news_selected, 3,
        "the cursor did not move with the rows"
    );
    assert_eq!(
        app.feeds["AAPL"].articles[app.news_selected].original.title, "Second",
        "the cursor changed rows under the reader"
    );

    let insider = alphai::insider_key("AAPL");
    app.feeds.insert(
        insider.clone(),
        FeedBundle::new(vec![uid_article("i1", "Filing")], None, None),
    );
    delta_page(
        &mut app,
        &insider,
        vec![uid_article("i2", "New filing")],
        "d3",
    );
    assert_eq!(app.news_selected, 3, "a merge off screen moved the cursor");
}

/// A failed poll is not a failed view: the feed stays, the reason goes under
/// the list, and polling stops until the reader retries, because nothing here
/// ever retries by itself.
#[test]
fn poll_error_keeps_the_feed_and_stops_polling() {
    let (mut app, mut cmds) = empty_app_with_cmds(vec!["AAPL".into()]);
    cache_empty_calendar(&mut app);
    app.view_idx = ui::view_index(ui::ViewId::News);
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(
            vec![article("Apple beats expectations", "AAPL", 9, "positive")],
            None,
            None,
        ),
    );
    app.apply_alphai(alphai::Event::PollError {
        key: "AAPL".into(),
        error: "AlphAI API 429: slow down".into(),
    });
    let screen = render(&mut app);
    assert!(
        screen.contains("Apple beats expectations"),
        "poll error blanked the feed:\n{screen}"
    );
    assert!(screen.contains("429"), "poll error not reported:\n{screen}");
    app.feeds.get_mut("AAPL").unwrap().polled =
        Instant::now() - std::time::Duration::from_secs(600);
    app.ensure_alphai_data();
    assert!(cmds.try_recv().is_err(), "a failed poll retried by itself");
}

/// A rejected poll position (400) or one past the archive horizon (403) is
/// not worth showing: drop it and prime a fresh one on the next tick.
#[test]
fn poll_reprime_drops_the_position_and_primes_again() {
    let (mut app, mut cmds) = empty_app_with_cmds(vec!["AAPL".into()]);
    app.view_idx = ui::view_index(ui::ViewId::News);
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(vec![article("First", "AAPL", 9, "positive")], None, None),
    );
    app.feeds.get_mut("AAPL").unwrap().delta_cursor = Some("stale".into());
    app.apply_alphai(alphai::Event::PollReprime { key: "AAPL".into() });
    let b = &app.feeds["AAPL"];
    assert_eq!(b.delta_cursor, None, "the rejected position survived");
    assert!(!b.poll_stopped, "a reprime must not stop polling");
    assert!(
        app.alphai_errors.is_empty(),
        "a reprime surfaced as an error"
    );
    app.feeds.get_mut("AAPL").unwrap().polled =
        Instant::now() - std::time::Duration::from_secs(600);
    app.ensure_alphai_data();
    assert!(
        matches!(
            cmds.try_recv(),
            Ok(alphai::Cmd::FetchNews {
                cursor: None,
                sort: alphai::Sort::Ingested,
                ..
            })
        ),
        "the next tick did not prime a fresh position"
    );
}

/// Every fetch pauses while an overlay is open, the poll included: merging
/// rows under a reader who is inside the article would move the list out
/// from under them.
#[test]
fn an_open_overlay_pauses_the_poll() {
    let (mut app, mut cmds) = empty_app_with_cmds(vec!["AAPL".into()]);
    app.view_idx = ui::view_index(ui::ViewId::News);
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(vec![article("First", "AAPL", 9, "positive")], None, None),
    );
    app.feeds.get_mut("AAPL").unwrap().polled =
        Instant::now() - std::time::Duration::from_secs(600);
    app.article_overlay.open = true;
    app.ensure_alphai_data();
    assert!(
        cmds.try_recv().is_err(),
        "polled with the article overlay open"
    );
    app.article_overlay.open = false;
    app.ensure_alphai_data();
    assert!(
        matches!(
            cmds.try_recv(),
            Ok(alphai::Cmd::FetchNews {
                sort: alphai::Sort::Ingested,
                ..
            })
        ),
        "the poll did not resume once the overlay closed"
    );
}

/// Trending is a fixed top-10 endpoint with no cursor and no `sort`, so its
/// tick stays the head refetch every feed used to do.
#[test]
fn trending_tick_stays_a_head_refetch() {
    let (mut app, mut cmds) = empty_app_with_cmds(vec!["AAPL".into()]);
    app.view_idx = ui::view_index(ui::ViewId::News);
    app.news_scope = NewsScope::Trending;
    app.feeds.insert(
        alphai::TRENDING_KEY.into(),
        FeedBundle::new(
            vec![article("Trending story", "AAPL", 9, "positive")],
            None,
            None,
        ),
    );
    let stale = Instant::now() - std::time::Duration::from_secs(600);
    let b = app.feeds.get_mut(alphai::TRENDING_KEY).unwrap();
    b.fetched = stale;
    b.polled = stale;
    app.ensure_alphai_data();
    assert!(
        matches!(cmds.try_recv(), Ok(alphai::Cmd::FetchTrending)),
        "trending stopped refetching its head"
    );
}

/// The TTL tick is a delta poll now, and a merge keeps the reader's place,
/// so it goes out wherever the cursor sits. It used to do nothing at all
/// below the top row, which left a scrolled reader with no updates.
#[test]
fn ttl_tick_polls_wherever_the_reader_is() {
    let (mut app, mut cmds) = empty_app_with_cmds(vec!["AAPL".into()]);
    cache_empty_calendar(&mut app);
    app.view_idx = ui::view_index(ui::ViewId::News);
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(
            vec![
                article("First", "AAPL", 9, "positive"),
                article("Second", "AAPL", 8, "positive"),
            ],
            None,
            None,
        ),
    );
    app.feeds.get_mut("AAPL").unwrap().polled =
        Instant::now() - std::time::Duration::from_secs(600);
    app.news_selected = 1;
    app.ensure_alphai_data();
    match cmds.try_recv() {
        Ok(alphai::Cmd::FetchNews { cursor, sort, .. }) => {
            assert_eq!(cursor, None, "the first poll primes a position");
            assert_eq!(
                sort,
                alphai::Sort::Ingested,
                "the tick must be a delta poll"
            );
        }
        other => panic!("expected a delta poll, got {:?}", other.is_ok()),
    }
    assert!(cmds.try_recv().is_err(), "one tick, one request");
}

/// The head fetch replaces the bundle, so it still waits for the top row —
/// but it is now the rarer side-payload refresh, several TTLs apart, and the
/// tick under a scrolled reader is a poll instead of nothing.
#[test]
fn head_refresh_still_waits_for_top_row() {
    let (mut app, mut cmds) = empty_app_with_cmds(vec!["AAPL".into()]);
    cache_empty_calendar(&mut app);
    app.view_idx = ui::view_index(ui::ViewId::News);
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(vec![article("First", "AAPL", 9, "positive")], None, None),
    );
    let stale = Instant::now() - std::time::Duration::from_secs(1_500);
    let b = app.feeds.get_mut("AAPL").unwrap();
    b.fetched = stale;
    b.polled = stale;
    app.news_selected = 1;
    app.ensure_alphai_data();
    assert!(
        matches!(
            cmds.try_recv(),
            Ok(alphai::Cmd::FetchNews {
                sort: alphai::Sort::Ingested,
                ..
            })
        ),
        "a head fetch cannot run under the reader"
    );
    // The poll comes back caught up, which also clears the in-flight guard.
    app.apply_alphai(alphai::Event::Feed {
        key: "AAPL".into(),
        articles: vec![],
        side: None,
        next_cursor: Some("delta1".into()),
        mode: alphai::FeedMode::Merge,
        min_relevance: None,
        categories: Default::default(),
        decision: None,
    });
    app.news_selected = 0;
    app.ensure_alphai_data();
    assert!(
        matches!(
            cmds.try_recv(),
            Ok(alphai::Cmd::FetchNews {
                cursor: None,
                sort: alphai::Sort::Published,
                ..
            })
        ),
        "no head refresh at the top row"
    );
}

/// Resolved [chart] and [ui] values seed the startup state (the session
/// keys keep toggling everything afterwards) and the t cycle walks the
/// configured presets.
#[test]
fn config_defaults_seed_startup_state() {
    let (_tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let (alphai_tx, _alphai_rx) = tokio::sync::mpsc::unbounded_channel();
    let source = make_source("yahoo", &Config::default()).unwrap();
    let mut app = App::new(AppInit {
        positions: Vec::new(),
        shared_symbols: Arc::new(RwLock::new(vec!["AAPL".into()])),
        symbols: vec!["AAPL".into()],
        sessions: Sessions::Regular,
        source: Arc::new(RwLock::new(source)),
        source_name: "yahoo",
        range: Range::D1,
        interval: Interval::M5,
        params: Arc::new(RwLock::new((Range::D1, Interval::M5, Sessions::Regular))),
        every: Arc::new(RwLock::new(std::time::Duration::from_secs(15))),
        rx,
        refresh: Arc::new(Notify::new()),
        alphai_tx,
        config: Config::default(),
        config_path: None,
        theme: Theme::default(),
        theme_name: crate::theme::DEFAULT_PRESET,
        chart: ChartDefaults {
            style: ChartStyle::Line,
            sma: false,
            ma_type: crate::indicators::MaType::Ema,
            rsi: false,
            volume: false,
            presets: vec![(Range::D5, Interval::M15), (Range::Y1, Interval::D1)],
            ..Default::default()
        },
        ui: UiDefaults {
            view_idx: ui::view_index(ui::ViewId::News),
            news_layout: NewsLayout::Stacked,
            news_scope: NewsScope::Market,
            news_min_score: 6,
            insider_min_score: 5,
            ..Default::default()
        },
        keymap: crate::keymap::Keymap::default(),
        alphai_enabled: false,
        config_error: None,
        source_fallback: true,
    });
    assert_eq!(app.view_idx, ui::view_index(ui::ViewId::News));
    assert_eq!(app.chart_style, ChartStyle::Line);
    assert!(!app.show_sma && !app.show_rsi && !app.show_volume);
    assert_eq!(app.ma_type, crate::indicators::MaType::Ema);
    assert_eq!(app.news_layout, NewsLayout::Stacked);
    assert_eq!(app.news_scope, NewsScope::Market);
    assert_eq!(app.news_min_score, 6);
    assert_eq!(app.insider_min_score, 5);
    // t cycles the configured presets, not the built-in table.
    press(&mut app, KeyCode::Char('t'));
    assert_eq!((app.range, app.interval), (Range::D5, Interval::M15));
    press(&mut app, KeyCode::Char('t'));
    assert_eq!((app.range, app.interval), (Range::Y1, Interval::D1));
    press(&mut app, KeyCode::Char('t'));
    assert_eq!((app.range, app.interval), (Range::D5, Interval::M15));
}

/// Empty config = the default look; a remapped accent slot recolors the
/// brand cell in the header.
#[test]
fn theme_accent_recolors_the_header() {
    use ratatui::style::Color;
    let mut app = fake_app();
    let fg_of_brand = |app: &mut App| {
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|f| ui::draw(f, app)).unwrap();
        terminal.backend().buffer().cell((1, 0)).unwrap().fg
    };
    assert_eq!(fg_of_brand(&mut app), Color::Cyan);
    app.theme.accent = Color::Magenta;
    assert_eq!(fg_of_brand(&mut app), Color::Magenta);
}

/// A pane too narrow for every column drops whole columns instead of
/// letting ratatui squeeze all of them (which turned prices into "206."
/// and ranges into "319.54–3" in the split view).
#[test]
fn narrow_watchlist_drops_columns_instead_of_truncating() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Table);
    // The assertions read the whole screen; the quote rail carries the
    // same numbers and would answer for the table's own columns.
    app.show_rail = false;
    let wide = render_sized(&mut app, 100, 12);
    assert!(wide.contains("Lo–Hi"), "screen:\n{wide}");
    assert!(wide.contains("214.50"), "screen:\n{wide}");

    // Room for everything but the range column.
    let mid = render_sized(&mut app, 60, 12);
    assert!(
        !mid.contains("Lo–Hi"),
        "range column should be gone:\n{mid}"
    );
    assert!(mid.contains("214.50"), "price truncated:\n{mid}");
    assert!(mid.contains("+7.25%"), "percent truncated:\n{mid}");

    // Narrower still: the absolute change goes too, the price stays whole.
    let narrow = render_sized(&mut app, 46, 12);
    assert!(
        !narrow.contains("+14.50"),
        "change should be gone:\n{narrow}"
    );
    assert!(narrow.contains("214.50"), "price truncated:\n{narrow}");
    assert!(narrow.contains("+7.25%"), "percent truncated:\n{narrow}");
}

/// Headlines wider than their column end in an ellipsis instead of being
/// chopped mid-word at the border.
#[test]
fn long_headlines_are_ellipsized() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::News);
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(
            vec![article(
                "Apple reports the single longest headline any newsroom has ever \
                 published about a quarterly earnings call",
                "AAPL",
                9,
                "positive",
            )],
            None,
            None,
        ),
    );
    let screen = render(&mut app);
    // The list row is cut with an ellipsis (the card pane still has it all).
    let row = screen
        .lines()
        .find(|l| l.contains('▶'))
        .unwrap_or_else(|| panic!("no selected row:\n{screen}"));
    assert!(row.contains('…'), "no ellipsis in the row:\n{screen}");
    assert!(!row.contains("newsroom"), "row not cut:\n{screen}");
}

#[test]
fn ellipsize_counts_characters_not_bytes() {
    assert_eq!(ui::ellipsize("abcdef", 4), "abc…");
    // Multi-byte input must not split a character (byte truncation panics).
    assert_eq!(ui::ellipsize("привет", 3), "пр…");
    assert_eq!(ui::ellipsize("short", 20), "short");
    // Width 0 means the caller does not know the column: pass it through.
    assert_eq!(ui::ellipsize("short", 0), "short");
}

/// The cycle key rebuilds the theme the same way a restart would: the
/// preset lands, the slots written out in `[theme]` still win, and the
/// frame style from `[ui] borders` survives.
#[test]
fn theme_key_cycles_presets_over_explicit_slots() {
    use crate::theme::Panels;
    use ratatui::style::Color;
    use ratatui::widgets::BorderType;

    let mut app = fake_app();
    app.config.theme = Some(std::collections::BTreeMap::from([(
        "up".to_string(),
        "#00c853".to_string(),
    )]));
    app.theme.panels = Panels::Lines(BorderType::Plain);
    app.set_theme("catppuccin-mocha");
    assert_eq!(app.theme.accent, Color::Rgb(0xcb, 0xa6, 0xf7));
    assert_eq!(
        app.theme.up,
        Color::Rgb(0x00, 0xc8, 0x53),
        "explicit slot lost"
    );
    assert_eq!(
        app.theme.panels,
        Panels::Lines(BorderType::Plain),
        "[ui] borders lost"
    );

    press(&mut app, KeyCode::Char('}'));
    assert_eq!(app.theme_name, "catppuccin-macchiato");
    assert_eq!(app.theme.accent, Color::Rgb(0xc6, 0xa0, 0xf6));

    // { walks back, so overshooting is one keypress to undo.
    press(&mut app, KeyCode::Char('{'));
    assert_eq!(app.theme_name, "catppuccin-mocha");
    press(&mut app, KeyCode::Char('}'));

    // Every preset is reachable from the keyboard, and the cycle wraps
    // back to where it started after a full lap.
    for _ in 0..crate::theme::PRESETS.len() {
        press(&mut app, KeyCode::Char('}'));
    }
    assert_eq!(app.theme_name, "catppuccin-macchiato");
    assert_eq!(app.theme.up, Color::Rgb(0x00, 0xc8, 0x53));
}

/// Save persists the picked preset into `[theme] preset`; picking the
/// built-in theme takes the line back out rather than writing a no-op.
#[test]
fn settings_theme_row_persists_the_preset() {
    let mut app = empty_app(vec!["AAPL".into()]);
    press(&mut app, KeyCode::Char('s'));
    while !matches!(
        settings_rows()[app.settings.cursor],
        SettingsRow::ThemeChoice
    ) {
        press(&mut app, KeyCode::Down);
    }
    let screen = render(&mut app);
    assert!(screen.contains("Theme"), "screen:\n{screen}");

    // Cycling previews live, like the p key does, and the arrows really
    // point somewhere: left walks back through the list, right forward.
    press(&mut app, KeyCode::Left);
    assert_eq!(
        app.settings.theme_choice,
        crate::theme::PRESETS[crate::theme::PRESETS.len() - 1].0,
        "left arrow must step back, not forward"
    );
    press(&mut app, KeyCode::Right);
    assert_eq!(app.settings.theme_choice, crate::theme::DEFAULT_PRESET);
    press(&mut app, KeyCode::Right);
    assert_eq!(app.settings.theme_choice, "catppuccin-mocha");
    assert_eq!(app.theme_name, "catppuccin-mocha");
    let cfg = app.settings_merged_config();
    assert_eq!(
        cfg.theme
            .as_ref()
            .and_then(|t| t.get("preset"))
            .map(String::as_str),
        Some("catppuccin-mocha")
    );

    // All the way back around to the built-in theme: no key, and no empty
    // [theme] table left behind either.
    for _ in 1..crate::theme::PRESETS.len() {
        press(&mut app, KeyCode::Right);
    }
    assert_eq!(app.settings.theme_choice, crate::theme::DEFAULT_PRESET);
    assert_eq!(app.settings_merged_config().theme, None);
}

/// The News layout row switches the view live and Save writes it to
/// `[ui] news_layout`; the default layout writes nothing, and a `[ui]`
/// table that only held it goes away with it.
#[test]
fn settings_news_layout_row_persists_the_layout() {
    let mut app = empty_app(vec!["AAPL".into()]);
    // What `config::resolve` gives a file without `[ui] borders`.
    app.theme.panels = crate::theme::Panels::default();
    press(&mut app, KeyCode::Char('s'));
    while !matches!(
        settings_rows()[app.settings.cursor],
        SettingsRow::NewsLayout
    ) {
        press(&mut app, KeyCode::Down);
    }
    let screen = render(&mut app);
    assert!(screen.contains("‹ chart ›"), "screen:\n{screen}");

    press(&mut app, KeyCode::Right);
    assert_eq!(app.news_layout, NewsLayout::Stacked, "the row applies live");
    press(&mut app, KeyCode::Left);
    press(&mut app, KeyCode::Left);
    assert_eq!(app.news_layout, NewsLayout::Side, "left walks back");
    let ui = app.settings_merged_config().ui.expect("[ui] written");
    assert_eq!(ui.news_layout.as_deref(), Some("side"));

    press(&mut app, KeyCode::Right);
    assert_eq!(app.news_layout, NewsLayout::Chart);
    assert_eq!(app.settings_merged_config().ui, None);
}

#[test]
fn settings_default_view_cycles_the_registry_without_switching_tabs() {
    let mut app = empty_app(vec!["AAPL".into()]);
    press(&mut app, KeyCode::Char('3'));
    app.open_settings();
    app.settings.cursor = settings_rows()
        .iter()
        .position(|row| matches!(row, SettingsRow::DefaultView))
        .unwrap();
    for (i, view) in ui::VIEWS.iter().enumerate() {
        let screen = render(&mut app);
        let value = format!("‹ {}:{} ›", ui::view_digit(i), view.title());
        assert!(screen.contains(&value), "{screen}");
        let cfg = app.settings_merged_config();
        let (resolved, warnings) = crate::config::resolve(&cfg, None);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(resolved.ui.view_idx, i);
        assert_eq!(app.view_id(), ui::ViewId::Table);
        press(&mut app, KeyCode::Right);
    }
    assert_eq!(
        app.settings.default_view_choice,
        ui::view_index(ui::ViewId::Split)
    );
    press(&mut app, KeyCode::Left);
    assert_eq!(app.settings.default_view_choice, ui::VIEWS.len() - 1);
    press(&mut app, KeyCode::Esc);
    app.open_settings();
    assert_eq!(
        app.settings.default_view_choice,
        ui::view_index(ui::ViewId::Split)
    );
}

#[test]
fn settings_summary_opens_only_on_save_and_survives_temporary_changes() {
    use crate::app::{SummaryLayout, SummaryStart};
    let (mut app, mut cmds) = empty_app_with_cmds(vec!["AAPL".into()]);
    cache_empty_calendar(&mut app);
    let path = std::env::temp_dir().join(format!("alphai-views-{}.toml", std::process::id()));
    app.config_path = Some(path.clone());
    let row = settings_rows()
        .iter()
        .position(|row| matches!(row, SettingsRow::SummaryOpens))
        .unwrap();
    let save = |app: &mut App| {
        app.settings.cursor = settings_rows().len() - 1;
        press(app, KeyCode::Enter);
        assert!(!app.settings.open, "{:?}", app.settings.message);
    };
    press(&mut app, KeyCode::Char('7'));
    press(&mut app, KeyCode::Char('x'));
    app.open_settings();
    app.settings.cursor = row;
    assert_eq!(app.settings.summary_choice, SummaryStart::Auto);
    press(&mut app, KeyCode::Left);
    let screen = render_sized(&mut app, 110, 40);
    assert!(
        screen.contains("‹ brief ›") && screen.contains("wide screens"),
        "{screen}"
    );
    press(&mut app, KeyCode::Esc);
    app.ensure_alphai_data();
    assert!(!app.in_brief() && cmds.try_recv().is_err());
    assert_eq!(app.summary_layout, SummaryLayout::Heatmap);

    app.open_settings();
    assert_eq!(app.settings.summary_choice, SummaryStart::Auto);
    app.settings.default_view_choice = ui::view_index(ui::ViewId::Summary);
    app.settings.cursor = row;
    press(&mut app, KeyCode::Left);
    save(&mut app);
    assert!(app.in_brief());
    let cfg = crate::config::load_from(&path).unwrap().unwrap();
    let (resolved, warnings) = crate::config::resolve(&cfg, None);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(resolved.ui.view_idx, ui::view_index(ui::ViewId::Summary));
    assert_eq!(resolved.ui.summary_start, SummaryStart::Brief);

    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char('x'));
    app.open_settings();
    app.settings.every_input = "30".into();
    save(&mut app);
    assert!(!app.in_brief());
    assert_eq!(app.summary_layout, SummaryLayout::Heatmap);
    press(&mut app, KeyCode::Char('3'));
    press(&mut app, KeyCode::Char('7'));
    assert!(app.in_brief());
    app.open_settings();
    app.settings.cursor = row;
    press(&mut app, KeyCode::Left);
    save(&mut app);
    assert!(!app.in_brief());
    assert_eq!(app.summary_layout, SummaryLayout::Compare);

    // Saving cards is an explicit opt-out even on a large terminal.
    app.open_settings();
    app.settings.cursor = row;
    for _ in 0..2 {
        press(&mut app, KeyCode::Left);
    }
    save(&mut app);
    let cfg = crate::config::load_from(&path).unwrap().unwrap();
    assert_eq!(cfg.ui.unwrap().summary_layout.as_deref(), Some("cards"));
    let _ = render_sized(&mut app, 190, 48);
    assert!(!app.in_brief());
    app.open_settings();
    app.settings.cursor = row;
    press(&mut app, KeyCode::Left);
    save(&mut app);
    let cfg = crate::config::load_from(&path).unwrap().unwrap();
    assert_eq!(cfg.ui.unwrap().summary_layout, None);
    let _ = render_sized(&mut app, 190, 48);
    assert!(app.in_brief());
    std::fs::remove_file(path).unwrap();
}

/// The Panels row switches between frame lines and tinted panels live, and
/// Save writes `[ui] borders`; the default (rounded lines) writes nothing.
#[test]
fn settings_borders_row_persists_the_look() {
    use crate::theme::Panels;
    use ratatui::widgets::BorderType;

    let mut app = empty_app(vec!["AAPL".into()]);
    app.theme.panels = Panels::default();
    press(&mut app, KeyCode::Char('s'));
    while !matches!(settings_rows()[app.settings.cursor], SettingsRow::Borders) {
        press(&mut app, KeyCode::Down);
    }
    let screen = render(&mut app);
    assert!(screen.contains("‹ rounded ›"), "screen:\n{screen}");

    press(&mut app, KeyCode::Right);
    assert_eq!(app.theme.panels, Panels::Lines(BorderType::Plain), "live");
    press(&mut app, KeyCode::Right);
    assert_eq!(app.theme.panels, Panels::Surface);
    let ui = app.settings_merged_config().ui.expect("[ui] written");
    assert_eq!(ui.borders.as_deref(), Some("none"));
    // A theme switch keeps the look the row picked.
    app.set_theme("dracula");
    assert_eq!(app.theme.panels, Panels::Surface);
    press(&mut app, KeyCode::Right);
    assert_eq!(
        app.theme.panels,
        Panels::Lines(BorderType::Rounded),
        "wraps"
    );
    assert_eq!(app.settings_merged_config().ui, None);
}

/// Every framed panel must come from `Theme::panel`, so a theme really
/// recolors the whole frame. Corners are the tell: nothing but a block
/// border draws them, and a panel built with a bare `Block::bordered()`
/// would keep the default color and the square corner set.
#[test]
fn borders_are_themed() {
    use ratatui::style::Color;
    const ROUNDED: [&str; 4] = ["╭", "╮", "╰", "╯"];
    const SQUARE: [&str; 4] = ["┌", "┐", "└", "┘"];

    let mut app = fake_app();
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(
            vec![article("Apple beats expectations", "AAPL", 9, "positive")],
            None,
            None,
        ),
    );
    app.feeds.insert(
        alphai::insider_key("AAPL"),
        FeedBundle::new(
            vec![filing("Apple insider sold $12.5M of stock", "direct")],
            None,
            None,
        ),
    );
    app.theme.border = Color::Rgb(1, 2, 3);
    // The panel the arrow keys move in wears the accent instead.
    app.theme.accent = Color::Rgb(4, 5, 6);

    for view in ui::VIEWS {
        app.view_idx = ui::view_index(view.id());
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        terminal.draw(|f| ui::draw(f, &mut app)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let mut corners = 0;
        for y in buffer.area.top()..buffer.area.bottom() {
            for x in buffer.area.left()..buffer.area.right() {
                let cell = buffer.cell((x, y)).unwrap();
                assert!(
                    !SQUARE.contains(&cell.symbol()),
                    "{:?}: a panel bypassed Theme::panel (square corner at {x},{y})",
                    view.id()
                );
                if ROUNDED.contains(&cell.symbol()) {
                    corners += 1;
                    assert!(
                        [Color::Rgb(1, 2, 3), Color::Rgb(4, 5, 6)].contains(&cell.fg),
                        "{:?}: unthemed border at {x},{y}: {:?}",
                        view.id(),
                        cell.fg
                    );
                }
            }
        }
        assert!(corners >= 4, "{:?}: no framed panel rendered", view.id());
    }
}

/// `[ui] borders = "none"`: every view draws its panels as surfaces, with
/// no frame line anywhere, and the gutter the frame leaves stays on the
/// theme's background so two panels never merge into one.
#[test]
fn surface_panels_draw_no_lines() {
    use crate::theme::Panels;
    use ratatui::style::Color;
    // Frame corners and the vertical edge. Horizontal dashes are left out:
    // chart grids and the calendar's "now" row draw their own.
    const EDGES: [&str; 9] = ["╭", "╮", "╰", "╯", "┌", "┐", "└", "┘", "│"];

    let mut app = fake_app();
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(
            vec![article("Apple beats expectations", "AAPL", 9, "positive")],
            None,
            None,
        ),
    );
    app.theme = crate::theme::PRESETS[1].1;
    app.theme.panels = Panels::Surface;
    let surface = app.theme.surface;
    assert_ne!(surface, Color::Reset);

    for view in ui::VIEWS {
        app.view_idx = ui::view_index(view.id());
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        terminal.draw(|f| ui::draw(f, &mut app)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let mut painted = 0;
        for y in buffer.area.top()..buffer.area.bottom() {
            for x in buffer.area.left()..buffer.area.right() {
                let cell = buffer.cell((x, y)).unwrap();
                assert!(
                    !EDGES.contains(&cell.symbol()),
                    "{:?}: frame line {:?} at {x},{y}",
                    view.id(),
                    cell.symbol()
                );
                if cell.bg == surface {
                    painted += 1;
                }
            }
        }
        assert!(painted > 0, "{:?}: no surface painted", view.id());
        // Column 0 is the gutter of the leftmost panel.
        let gutter = buffer.cell((0, 5)).unwrap();
        assert_ne!(
            gutter.bg,
            surface,
            "{:?}: gutter took the surface",
            view.id()
        );
    }
}

/// Save must start from the loaded config and replace only the settings
/// screen's own fields, so file-only sections like [theme] survive it.
#[test]
fn settings_save_merge_preserves_file_only_sections() {
    let mut app = fake_app();
    app.config.set_position(&Position {
        symbol: "AAPL".into(),
        qty: 12.0,
        avg_price: 182.31,
    });
    app.config.theme = Some(std::collections::BTreeMap::from([(
        "accent".to_string(),
        "magenta".to_string(),
    )]));
    app.open_settings();
    app.settings
        .key_values
        .insert("alphai", "ak_live_new".into());
    let merged = app.settings_merged_config();
    assert_eq!(
        merged
            .theme
            .as_ref()
            .and_then(|t| t.get("accent"))
            .map(String::as_str),
        Some("magenta")
    );
    assert_eq!(
        merged.keys.get("alphai").map(String::as_str),
        Some("ak_live_new")
    );
    assert_eq!(
        merged.watchlist,
        vec!["AAPL".to_string(), "MSFT".to_string()]
    );
    // Positions are written by their own prompt, so Save has to carry the
    // loaded ones through untouched rather than drop them.
    assert_eq!(merged.positions, app.config.positions);
    assert_eq!(merged.positions.len(), 1);
}

/// The single-copy guards must hold for every feed kind: the insider tick
/// polls too, and its head refresh still waits for the top row. Delta mode
/// matters most here, since a Form 4 is filed days after its trade and
/// lands below the head of the published page.
#[test]
fn insider_tick_polls_and_head_refresh_waits_for_top_row() {
    let (mut app, mut cmds) = empty_app_with_cmds(vec!["AAPL".into()]);
    cache_empty_calendar(&mut app);
    app.view_idx = ui::view_index(ui::ViewId::Insider);
    let key = alphai::insider_key("AAPL");
    app.feeds.insert(
        key.clone(),
        FeedBundle::new(
            vec![
                filing("Apple insider sold $12.5M of stock", "direct"),
                filing("Officer bought 10,000 shares", "indirect"),
            ],
            None,
            None,
        ),
    );
    let stale = Instant::now() - std::time::Duration::from_secs(1_500);
    let b = app.feeds.get_mut(&key).unwrap();
    b.fetched = stale;
    b.polled = stale;
    app.news_selected = 1;
    app.ensure_alphai_data();
    assert!(
        matches!(
            cmds.try_recv(),
            Ok(alphai::Cmd::FetchInsider {
                sort: alphai::Sort::Ingested,
                ..
            })
        ),
        "insider head fetch ran under the reader"
    );
    app.apply_alphai(alphai::Event::Feed {
        key: key.clone(),
        articles: vec![],
        side: None,
        next_cursor: Some("delta1".into()),
        mode: alphai::FeedMode::Merge,
        min_relevance: None,
        categories: Default::default(),
        decision: None,
    });
    app.news_selected = 0;
    app.ensure_alphai_data();
    assert!(
        matches!(
            cmds.try_recv(),
            Ok(alphai::Cmd::FetchInsider {
                cursor: None,
                sort: alphai::Sort::Published,
                ..
            })
        ),
        "no insider head refresh at the top row"
    );
}

#[test]
fn settings_alphai_key_hint_when_missing() {
    if std::env::var("ALPHAI_API_KEY").is_ok() {
        return; // the env-override hint takes precedence; nothing to assert
    }
    let mut app = fake_app();
    app.open_settings();
    let screen = render(&mut app);
    assert!(
        screen.contains("get free on alphai.io/developers"),
        "missing-key hint absent:\n{screen}"
    );
    // Once a key is stored the hint disappears.
    app.config
        .keys
        .insert("alphai".into(), "ak_live_abcdefgh1234".into());
    app.open_settings();
    let screen = render(&mut app);
    assert!(
        !screen.contains("get free on alphai.io/developers"),
        "hint shown next to a configured key:\n{screen}"
    );
}

/// Beside every key and choice the whole hint is on screen: the box is 76
/// columns and a longer one would lose its end without a word.
#[test]
fn settings_hints_fit_the_box() {
    use crate::source::registry::SOURCES;
    let mut app = fake_app();
    for stored in ["", "a-long-stored-key-1234"] {
        for name in SOURCES.iter().flat_map(|s| s.key_fields) {
            app.config
                .keys
                .insert(name.config_name.into(), stored.into());
        }
        app.config.keys.insert("alphai".into(), stored.into());
        for source in SOURCES {
            app.open_settings();
            app.settings.source_choice = source.id.into();
            let screen = render_sized(&mut app, 110, 60);
            let (area, _) = app.hits.modal.expect("the box is open");
            // "Optional" is about the sources not in use: the chosen one says
            // when it cannot work without its key.
            let missing = |f: &&crate::config::KeyField| std::env::var(f.env_var).is_err();
            let needed = source.key_fields.iter().filter(missing).count();
            let warned = screen.matches("needed for prices").count();
            assert_eq!(
                warned,
                if stored.is_empty() { needed } else { 0 },
                "{screen}"
            );
            for line in screen
                .lines()
                .skip(usize::from(area.y) + 1)
                .take(usize::from(area.height) - 2)
            {
                let last = line.chars().nth(usize::from(area.right()) - 2);
                assert!(matches!(last, Some(' ' | '─')), "{}: {line}", source.id);
            }
        }
    }
}

#[test]
fn settings_overlay_masks_keys() {
    let mut app = fake_app();
    app.config
        .keys
        .insert("alphai".into(), "ak_live_abcdefgh1234".into());
    app.config
        .keys
        .insert("alpaca_secret".into(), "alpaca-secret-abcd9876".into());
    app.open_settings();
    let screen = render(&mut app);
    assert!(screen.contains("Settings"), "screen:\n{screen}");
    // The AlphAI key leads; the other keys come after prices and say they
    // are optional.
    let at = |text: &str| {
        screen
            .find(text)
            .unwrap_or_else(|| panic!("no {text}:\n{screen}"))
    };
    let order = [
        "AlphAI · news",
        "AlphAI key",
        "Prices",
        "Other price sources · optional",
        "Finnhub key",
        "Enter opens",
        "Look",
    ];
    assert!(order.windows(2).all(|w| at(w[0]) < at(w[1])), "{screen}");
    assert!(screen.contains("Pre/after hours"), "screen:\n{screen}");
    assert!(screen.contains("Alpaca secret"), "screen:\n{screen}");
    assert!(screen.contains("Enter opens"), "screen:\n{screen}");
    assert!(screen.contains("‹ alphai ›"), "screen:\n{screen}");
    assert!(screen.contains("ak_liv…1234"), "screen:\n{screen}");
    assert!(
        !screen.contains("ak_live_abcdefgh1234"),
        "raw key leaked to screen:\n{screen}"
    );
    assert!(screen.contains("alpaca…9876"), "screen:\n{screen}");
    assert!(
        !screen.contains("alpaca-secret-abcd9876"),
        "raw alpaca secret leaked to screen:\n{screen}"
    );
    app.settings.cursor = settings_rows()
        .iter()
        .position(|row| matches!(row, SettingsRow::Key(field) if field.config_name == "alphai"))
        .unwrap();
    press(&mut app, KeyCode::Enter);
    let screen = render(&mut app);
    assert!(screen.contains("••••▏") && !screen.contains("ak_live_"));
    app.handle_key(KeyEvent::new(
        KeyCode::Char('u'),
        crossterm::event::KeyModifiers::CONTROL,
    ));
    assert!(app.settings.input.is_empty());
    press(&mut app, KeyCode::Char('x'));
    press(&mut app, KeyCode::Esc);
    assert!(app.settings.input.is_empty());
    assert_eq!(app.settings.key_values["alphai"], "ak_live_abcdefgh1234");
}

#[test]
fn first_run_with_a_key_goes_straight_to_the_split_feed() {
    let (mut app, mut cmds) = empty_app_with_cmds(vec!["AAPL".into()]);
    assert_eq!(app.view_id(), ui::ViewId::Split);
    assert!(!app.settings.open && !app.prompt.open);
    assert!(!render(&mut app).contains("Connect AlphAI"));
    cache_empty_calendar(&mut app);
    app.ensure_alphai_data();
    // The overview's one request for every ticker, then the first one's feed.
    assert!(matches!(cmds.try_recv(), Ok(alphai::Cmd::FetchRadar(r)) if r.tickers == ["AAPL"]));
    assert!(matches!(cmds.try_recv(), Ok(alphai::Cmd::FetchNews {
        symbol: Some(s), ..
    }) if s == "AAPL"));
    assert!(cmds.try_recv().is_err());
}

#[test]
fn connecting_saves_just_the_masked_key_and_waits_for_the_worker() {
    let (mut app, mut cmds) = empty_app_with_cmds(vec!["NVDA".into()]);
    app.alphai_enabled = false;
    let dir = std::env::temp_dir().join(format!("alphai-tui-connect-{}", std::process::id()));
    let path = dir.join("config.toml");
    let _ = std::fs::remove_dir_all(&dir);
    app.config_path = Some(path.clone());
    app.ensure_alphai_data();
    assert!(!path.exists() && cmds.try_recv().is_err());

    press(&mut app, KeyCode::Enter);
    assert!(app.prompt.open && !app.settings.open);
    press(&mut app, KeyCode::Enter);
    assert!(app.prompt.error.is_some());
    let key = "test-private-value".repeat(5);
    for c in key.chars() {
        press(&mut app, KeyCode::Char(c));
    }
    let screen = render_sized(&mut app, 80, 24);
    assert!(screen.contains("••••▏") && !screen.contains("test-private"));
    press(&mut app, KeyCode::Esc);
    assert!(!app.prompt.open && app.prompt.input.is_empty());
    assert!(!path.exists() && cmds.try_recv().is_err());

    press(&mut app, KeyCode::Enter);
    for c in format!(" {key} ").chars() {
        press(&mut app, KeyCode::Char(c));
    }
    press(&mut app, KeyCode::Enter);
    assert!(app.alphai_enabled && !app.prompt.open && app.prompt.input.is_empty());
    let saved = crate::config::load_from(&path).unwrap().unwrap();
    assert_eq!(saved.keys["alphai"], key);
    assert_eq!(saved, app.config);
    assert!(saved.watchlist.is_empty());
    assert!(matches!(cmds.try_recv(), Ok(alphai::Cmd::SetKey(Some(k))) if k == key));
    app.ensure_alphai_data();
    assert!(cmds.try_recv().is_err());
    app.apply_alphai(alphai::Event::KeyChanged);
    cache_empty_calendar(&mut app);
    app.ensure_alphai_data();
    assert!(matches!(cmds.try_recv(), Ok(alphai::Cmd::FetchRadar(r)) if r.tickers == ["NVDA"]));
    assert!(matches!(cmds.try_recv(), Ok(alphai::Cmd::FetchNews {
        symbol: Some(s), ..
    }) if s == "NVDA"));
    assert!(cmds.try_recv().is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn failed_key_save_keeps_the_prompt_open_and_the_api_off() {
    let (mut app, mut cmds) = empty_app_with_cmds(vec!["AAPL".into()]);
    app.alphai_enabled = false;
    assert!(app.config_path.is_none());
    press(&mut app, KeyCode::Enter);
    app.prompt.input = "private-input".into();
    press(&mut app, KeyCode::Enter);
    let screen = render(&mut app);
    assert!(!screen.contains("private-input") && screen.contains("No config directory"));
    assert!(app.prompt.open && !app.alphai_enabled && app.config.keys.is_empty());
    assert!(cmds.try_recv().is_err());
}

/// The pre/after hours row says what its choice comes to under the source
/// on screen, and so do the key rows; Save writes `extended_source`
/// (nothing for auto), and alpaca without the Alpaca keys blocks Save
/// rather than saving a choice that would quietly read as the source's own.
#[test]
fn settings_pre_after_hours_row_explains_and_persists() {
    if ["APCA_API_KEY_ID", "APCA_API_SECRET_KEY", "TIINGO_API_KEY"]
        .iter()
        .any(|v| std::env::var(v).is_ok())
    {
        return; // env keys change what the hints say
    }
    let mut app = empty_app(vec!["AAPL".into()]);
    press(&mut app, KeyCode::Char('s'));
    app.settings.source_choice = "tiingo".into();
    app.settings
        .key_values
        .insert("tiingo", "tiingo-key-abcdef".into());
    while !matches!(
        settings_rows()[app.settings.cursor],
        SettingsRow::ExtendedSource
    ) {
        press(&mut app, KeyCode::Down);
    }
    let screen = render_sized(&mut app, 110, 36);
    assert!(screen.contains("‹ auto ›"), "screen:\n{screen}");
    assert!(
        screen.contains("→ Yahoo, all exchanges"),
        "no Alpaca keys, so auto is Yahoo:\n{screen}"
    );
    assert!(screen.contains("Whole-market prints"), "screen:\n{screen}");
    assert!(screen.contains("used for prices"), "screen:\n{screen}");

    app.settings
        .key_values
        .insert("alpaca_key_id", "PKTEST1234567".into());
    app.settings
        .key_values
        .insert("alpaca_secret", "secret-abcdefgh".into());
    let screen = render_sized(&mut app, 110, 36);
    assert!(
        screen.contains("→ Alpaca SIP, all exchanges, 15 min late"),
        "screen:\n{screen}"
    );
    assert!(
        screen.contains("used for pre/after hours"),
        "the Alpaca rows say why they matter:\n{screen}"
    );

    press(&mut app, KeyCode::Right);
    assert_eq!(app.settings.extended_choice, ExtendedSource::Same);
    let screen = render_sized(&mut app, 110, 36);
    assert!(
        screen.contains("→ tiingo's own, IEX only"),
        "screen:\n{screen}"
    );
    assert_eq!(
        app.settings_merged_config().extended_source.as_deref(),
        Some("same")
    );

    press(&mut app, KeyCode::Right);
    assert_eq!(app.settings.extended_choice, ExtendedSource::Alpaca);
    app.settings
        .key_values
        .insert("alpaca_secret", String::new());
    let screen = render_sized(&mut app, 110, 36);
    assert!(
        screen.contains("needs the Alpaca keys below"),
        "screen:\n{screen}"
    );
    while !matches!(settings_rows()[app.settings.cursor], SettingsRow::Save) {
        press(&mut app, KeyCode::Down);
    }
    press(&mut app, KeyCode::Enter);
    assert!(app.settings.open, "Save went through without the keys");
    assert!(
        app.settings
            .message
            .as_deref()
            .is_some_and(|m| m.contains("Alpaca key ID and secret")),
        "{:?}",
        app.settings.message
    );
    assert_eq!(app.config.extended_source, None);

    app.settings.extended_choice = ExtendedSource::Auto;
    assert_eq!(app.settings_merged_config().extended_source, None);
}

/// A new pre/after hours provider rebuilds the source but keeps the prices
/// on screen: they come from the same feed as before.
#[test]
fn settings_pre_after_hours_change_keeps_the_prices() {
    let mut app = fake_app();
    app.open_settings();
    app.settings.extended_choice = ExtendedSource::Same;
    app.settings.cursor = settings_rows()
        .iter()
        .position(|row| matches!(row, SettingsRow::Save))
        .unwrap();
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.config.extended_source.as_deref(), Some("same"));
    assert_eq!(app.source_name, "yahoo");
    assert_eq!(app.data.len(), 2, "the prices on screen were dropped");
}

/// The Poll every settings row: seeded from the live interval, edited like a
/// key field, validated and applied on Save. config_path is None here so the
/// file write fails, but the live interval and in-memory config still apply.
#[test]
fn settings_poll_every_saves_and_applies_live() {
    let mut app = empty_app(vec!["AAPL".into()]);
    press(&mut app, KeyCode::Char('s'));
    assert!(app.settings.open);
    assert_eq!(app.settings.every_input, "15");
    let screen = render(&mut app);
    assert!(screen.contains("Poll every"), "screen:\n{screen}");
    assert!(screen.contains("15s"), "screen:\n{screen}");

    while !matches!(settings_rows()[app.settings.cursor], SettingsRow::PollEvery) {
        press(&mut app, KeyCode::Down);
    }
    press(&mut app, KeyCode::Enter);
    assert!(app.settings.editing);
    press(&mut app, KeyCode::Backspace);
    press(&mut app, KeyCode::Backspace);
    press(&mut app, KeyCode::Char('5'));
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.settings.every_input, "5");

    while !matches!(settings_rows()[app.settings.cursor], SettingsRow::Save) {
        press(&mut app, KeyCode::Down);
    }
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.config.every, Some(5));
    // Reopening reseeds from the shared interval the poller reads: the live
    // value really changed.
    app.open_settings();
    assert_eq!(app.settings.every_input, "5");
}

/// A bad interval blocks Save with a message instead of half-applying.
#[test]
fn settings_poll_every_rejects_bad_input() {
    for bad in ["abc", "1", "0", ""] {
        let mut app = empty_app(vec!["AAPL".into()]);
        press(&mut app, KeyCode::Char('s'));
        app.settings.every_input = bad.to_string();
        while !matches!(settings_rows()[app.settings.cursor], SettingsRow::Save) {
            press(&mut app, KeyCode::Down);
        }
        press(&mut app, KeyCode::Enter);
        assert!(
            app.settings.open,
            "at {bad:?}: settings closed on bad input"
        );
        assert!(
            app.settings
                .message
                .as_deref()
                .is_some_and(|m| m.contains("poll interval")),
            "at {bad:?}: no validation message"
        );
        assert_eq!(app.config.every, None, "at {bad:?}: bad value persisted");
        app.open_settings();
        assert_eq!(
            app.settings.every_input, "15",
            "at {bad:?}: live interval changed"
        );
    }
}

// ---------------------------------------------------------------------------
// Earnings view, the article card's read, and the request budget behind both.

/// One ticker's earnings payload, trimmed to what a render needs.
fn earnings_data(ticker: &str, next: &str, metrics: &str) -> alphai::TickerEarnings {
    let next = if next.is_empty() {
        "null".to_string()
    } else {
        format!("\"{next}\"")
    };
    serde_json::from_str(&format!(
        r#"{{
          "ticker": "{ticker}",
          "next_report_date": {next},
          "reports": [{{
            "uid": "earn1",
            "time_published": "2026-08-26T20:21:19Z",
            "title": "{ticker} CORP: Results of Operations and Financial Condition",
            "source_type": "sec_form8k",
            "ticker": "{ticker}",
            "fiscal_period": "Second Quarter Fiscal 2027",
            "analysis": {{
              "company": "{ticker} CORP",
              "ticker": "{ticker}",
              "fiscal_period": "Second Quarter Fiscal 2027",
              "period_end": "July 26, 2026",
              "headline": "{ticker} announces second quarter results",
              "verdict": "strong",
              "verdict_reason": "Revenue grew 18% sequentially.",
              "key_metrics": [{metrics}],
              "segments": [{{"name": "Data Center", "revenue": "$89.0 billion",
                             "yoy_change": "117%", "qoq_change": "18%",
                             "driver": "Vera Rubin ramping."}}],
              "guidance": {{"period": "Third quarter fiscal 2027",
                           "revenue": "$108.0 billion, plus or minus 2%",
                           "gross_margin": null, "operating_expenses": null,
                           "tax_rate": null, "other": []}},
              "vs_prior_guidance": [],
              "capital_returns": [], "balance_sheet_cash_flow": [], "drivers": [],
              "concerns": ["No China compute revenue is assumed."],
              "what_to_watch": [], "quotes": [],
              "analysis": "The quarter was strong.",
              "missing_items": [],
              "numbers_verified_from_document": true
            }}
          }}]
        }}"#
    ))
    .unwrap()
}

const FULL_METRICS: &str = r#"
  {"name": "Revenue", "value": "$96,221 million", "basis": "GAAP",
   "prior_year": "$46,743 million", "prior_quarter": "$81,615 million",
   "yoy_change": "106%", "qoq_change": "18%"},
  {"name": "Cost of revenue", "value": "$24,079 million", "basis": "GAAP",
   "prior_year": "$12,890 million", "prior_quarter": "$20,458 million",
   "yoy_change": null, "qoq_change": null},
  {"name": "Basic earnings per share", "value": "$2.47 per share", "basis": "GAAP",
   "prior_year": "$1.08 per share", "prior_quarter": null,
   "yoy_change": null, "qoq_change": null},
  {"name": "Diluted earnings per share", "value": "$2.46 per diluted share", "basis": "GAAP",
   "prior_year": "$1.08 per diluted share", "prior_quarter": "$2.39 per diluted share",
   "yoy_change": "128%", "qoq_change": "3%"}
"#;

/// Deliver a fetched payload the way the background task would.
fn earnings_fetch(app: &mut App, symbol: &str, data: alphai::TickerEarnings) {
    app.apply_alphai(alphai::Event::Earnings {
        key: alphai::earnings_key(symbol),
        data: Box::new(data),
    });
}

fn earnings_app(
    metrics: &str,
    next: &str,
) -> (App, tokio::sync::mpsc::UnboundedReceiver<alphai::Cmd>) {
    let (mut app, cmds) = empty_app_with_cmds(vec!["NVDA".into(), "AVGO".into()]);
    app.view_idx = ui::view_index(ui::ViewId::Earnings);
    let data = earnings_data("NVDA", next, metrics);
    earnings_fetch(&mut app, "NVDA", data);
    (app, cmds)
}

#[test]
fn earnings_view_renders_a_read() {
    let (mut app, _cmds) = earnings_app(FULL_METRICS, "2026-11-17");
    app.frozen_now = Some("2026-11-16T12:00:00Z".parse().unwrap());
    let screen = render_sized(&mut app, 110, 32);
    assert!(
        screen.contains("Second Quarter Fiscal 2027"),
        "screen:\n{screen}"
    );
    assert!(
        screen.contains("strong"),
        "the verdict is the one colored word"
    );
    assert!(
        screen.contains("prior Q") && screen.contains("y/y"),
        "screen:\n{screen}"
    );
    assert!(
        screen.contains("$96,221M"),
        "figures shorten units, not numbers"
    );
    assert!(
        !screen.contains("$96.2B"),
        "a rounded figure is a new number"
    );
    assert!(screen.contains("Data Center"), "segments render");
    assert!(
        screen.contains("Third quarter fiscal 2027"),
        "guidance renders"
    );
    assert!(
        screen.contains("No China compute revenue"),
        "concerns render"
    );
    assert!(
        screen.contains("next report Nov 17, 2026"),
        "screen:\n{screen}"
    );
}

/// The most common screen of the feature: covered, nothing published yet.
/// It has to read as an answer, not as a failure.
#[test]
fn earnings_empty_state_shows_the_next_report_date() {
    let (mut app, _cmds) = empty_app_with_cmds(vec!["AVGO".into()]);
    app.frozen_now = Some("2026-09-01T12:00:00Z".parse().unwrap());
    app.view_idx = ui::view_index(ui::ViewId::Earnings);
    earnings_fetch(
        &mut app,
        "AVGO",
        serde_json::from_str(r#"{"ticker":"AVGO","reports":[],"next_report_date":"2026-09-02"}"#)
            .unwrap(),
    );
    let screen = render(&mut app);
    assert!(
        screen.contains("No earnings read for AVGO yet"),
        "screen:\n{screen}"
    );
    assert!(
        screen.contains("next report Sep 2, 2026"),
        "screen:\n{screen}"
    );
    assert!(
        !screen.to_lowercase().contains("error"),
        "screen:\n{screen}"
    );
    assert!(!screen.contains("press r"), "nothing here is retryable");

    // No confirmed date is a different sentence, and still not an error.
    earnings_fetch(
        &mut app,
        "AVGO",
        serde_json::from_str(r#"{"ticker":"AVGO","reports":[],"next_report_date":null}"#).unwrap(),
    );
    let screen = render(&mut app);
    assert!(
        screen.contains("No next report date is available"),
        "screen:\n{screen}"
    );
}

/// A 404 is a state, not a failure: offering a retry that can never work is
/// exactly the loop the budget rules forbid.
#[test]
fn earnings_unknown_ticker_is_terminal() {
    let (mut app, _cmds) = empty_app_with_cmds(vec!["BTC-USD".into()]);
    app.view_idx = ui::view_index(ui::ViewId::Earnings);
    let data = alphai::TickerEarnings {
        unknown: true,
        ..Default::default()
    };
    earnings_fetch(&mut app, "BTC-USD", data);
    let screen = render(&mut app);
    assert!(
        screen.contains("no earnings coverage for BTC-USD"),
        "screen:\n{screen}"
    );
    assert!(!screen.contains("press r"), "screen:\n{screen}");
}

/// Thirty numeric rows only read if the eye can get from a name to its
/// figures: alternating bands and a leader of dots do that work.
#[test]
fn earnings_metric_rows_are_banded_and_led() {
    let (mut app, _cmds) = earnings_app(FULL_METRICS, "2026-11-17");
    let screen = render_sized(&mut app, 200, 32);
    assert!(
        screen.contains("Revenue   · ·"),
        "no leader between a short name and its figures:\n{screen}"
    );

    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 32)).unwrap();
    terminal.draw(|f| ui::draw(f, &mut app)).unwrap();
    let buffer = terminal.backend().buffer().clone();
    // Locate the two rows by their own figures, so this measures the metric
    // rows themselves and not whatever prose happens to sit above them.
    let row_of = |needle: &str| {
        (0..32)
            .find(|y| {
                (0..200)
                    .map(|x| buffer.cell((x, *y)).unwrap().symbol())
                    .collect::<String>()
                    .contains(needle)
            })
            .unwrap_or_else(|| panic!("no row carrying {needle}"))
    };
    let revenue = row_of("$96,221M");
    let next = row_of("$24,079M");
    assert_eq!(next, revenue + 1, "the two rows are not neighbours");
    assert_ne!(
        buffer.cell((4, revenue)).unwrap().style(),
        buffer.cell((4, next)).unwrap().style(),
        "neighbouring metric rows render identically, so nothing bands them"
    );
}

#[test]
fn earnings_view_fits_80x24() {
    let (mut app, _cmds) = earnings_app(FULL_METRICS, "2026-11-17");
    let screen = render_sized(&mut app, 80, 24);
    assert!(screen.contains("strong"), "screen:\n{screen}");
    assert!(screen.contains("value"), "the column header survives");
    assert!(screen.contains("$96,221M"), "screen:\n{screen}");
}

/// Budget: nothing is fetched for a view that is not on screen, the fetch
/// is one request per ticker, and a second pass is absorbed by the inflight
/// guard rather than spending another.
#[test]
fn earnings_fetch_is_demand_driven() {
    let (mut app, mut cmds) = empty_app_with_cmds(vec!["NVDA".into()]);
    app.view_idx = ui::view_index(ui::ViewId::Table);
    app.ensure_alphai_data();
    while let Ok(cmd) = cmds.try_recv() {
        assert!(
            !matches!(cmd, alphai::Cmd::FetchEarnings { .. }),
            "a hidden view fetched its earnings"
        );
    }

    app.view_idx = ui::view_index(ui::ViewId::Earnings);
    app.ensure_alphai_data();
    let mut fetches = 0;
    while let Ok(cmd) = cmds.try_recv() {
        if matches!(cmd, alphai::Cmd::FetchEarnings { .. }) {
            fetches += 1;
        }
    }
    assert_eq!(fetches, 1, "one request per ticker");

    app.ensure_alphai_data();
    assert!(
        cmds.try_recv().is_err(),
        "a second pass fetched again while the first was in flight"
    );

    earnings_fetch(
        &mut app,
        "NVDA",
        earnings_data("NVDA", "2026-11-17", FULL_METRICS),
    );
    app.ensure_alphai_data();
    assert!(
        cmds.try_recv().is_err(),
        "a fresh read refetched inside its TTL"
    );
}

/// Walking the watchlist costs one request per round trip, not one per
/// frame: only one earnings fetch may be in flight at a time.
#[test]
fn earnings_arrows_do_not_burst_requests() {
    let (mut app, mut cmds) = empty_app_with_cmds(vec!["NVDA".into(), "AVGO".into()]);
    app.view_idx = ui::view_index(ui::ViewId::Earnings);
    app.ensure_alphai_data();
    press(&mut app, KeyCode::Right);
    app.ensure_alphai_data();
    press(&mut app, KeyCode::Left);
    app.ensure_alphai_data();
    let fetches = std::iter::from_fn(|| cmds.try_recv().ok())
        .filter(|c| matches!(c, alphai::Cmd::FetchEarnings { .. }))
        .count();
    assert_eq!(fetches, 1, "arrow keys queued a request per frame");
}

/// r refreshes what is on screen and nothing else.
#[test]
fn earnings_refresh_touches_only_the_visible_surface() {
    let (mut app, _cmds) = earnings_app(FULL_METRICS, "2026-11-17");
    app.feeds.insert(
        "NVDA".into(),
        FeedBundle::new(vec![article("Kept", "NVDA", 8, "positive")], None, None),
    );
    app.calendar = Some(crate::app::CalendarSlot {
        events: Vec::new(),
        fetched: Instant::now(),
        from: "2026-09-10".parse().unwrap(),
        to: "2026-11-02".parse().unwrap(),
    });
    press(&mut app, KeyCode::Char('r'));
    assert!(
        !app.earnings.contains_key("NVDA"),
        "r left the stale read in place"
    );
    assert!(
        app.feeds.contains_key("NVDA"),
        "r dropped a feed it was not showing"
    );
    assert!(
        app.calendar.is_some(),
        "r must not treat an empty successful calendar as a failure"
    );

    // A calendar that holds events is not worth a second request: the
    // schedule moves about once a month.
    earnings_fetch(
        &mut app,
        "NVDA",
        earnings_data("NVDA", "2026-11-17", FULL_METRICS),
    );
    app.apply_alphai(alphai::Event::Calendar {
        events: vec![alphai::CalendarEvent::default()],
        from: "2026-09-10".into(),
        to: "2026-11-02".into(),
    });
    press(&mut app, KeyCode::Char('r'));
    assert!(
        app.calendar.is_some(),
        "r spent a request on a fresh calendar"
    );
}

/// The body is a document: up/down scroll it, left/right walk the watchlist.
#[test]
fn earnings_arrows_switch_ticker_and_jk_scroll() {
    let (mut app, _cmds) = earnings_app(FULL_METRICS, "2026-11-17");
    render_sized(&mut app, 110, 20);
    press(&mut app, KeyCode::Char('j'));
    assert_eq!(
        app.earnings_scroll, 1,
        "j moved the watchlist instead of the page"
    );
    assert_eq!(app.selected, 0);
    press(&mut app, KeyCode::Right);
    assert_eq!(app.selected, 1, "left/right walk the watchlist");
    assert_eq!(app.earnings_scroll, 0, "the new ticker starts at the top");
    render_sized(&mut app, 110, 20);
}

/// The card shows a read only when one is already cached, and never fetches
/// on its own: scrolling a feed of filings has to stay free.
#[test]
fn earnings_card_renders_from_cache_and_never_fetches() {
    let (mut app, mut cmds) = empty_app_with_cmds(vec!["NVDA".into()]);
    app.view_idx = ui::view_index(ui::ViewId::News);
    let mut row = article("NVDA CORP: Results of Operations", "NVDA", 9, "positive");
    row.original.uid = "earn1".into();
    row.original.source_domain = "sec.gov".into();
    row.original.source = "SEC EDGAR 8-K".into();
    head_fetch(
        &mut app,
        "NVDA",
        vec![row],
        Some(crate::config::DEFAULT_NEWS_MIN_SCORE),
    );

    // Nothing cached yet: a pointer to the view, and no request.
    let screen = render_sized(&mut app, 110, 32);
    assert!(screen.contains("Earnings read"), "screen:\n{screen}");
    assert!(screen.contains("press 6"), "screen:\n{screen}");
    while let Ok(cmd) = cmds.try_recv() {
        assert!(
            !matches!(cmd, alphai::Cmd::FetchEarnings { .. }),
            "the card fetched a read by itself"
        );
    }

    earnings_fetch(
        &mut app,
        "NVDA",
        earnings_data("NVDA", "2026-11-17", FULL_METRICS),
    );
    let screen = render_sized(&mut app, 110, 32);
    assert!(screen.contains("Q2 FY27"), "screen:\n{screen}");
    assert!(screen.contains("Revenue"), "screen:\n{screen}");
    while let Ok(cmd) = cmds.try_recv() {
        assert!(
            !matches!(cmd, alphai::Cmd::FetchEarnings { .. }),
            "rendering the card fetched"
        );
    }
}

/// In a feed full of coverage of one quarter, the filing itself is the row
/// that carries a read, and the category cell says so.
#[test]
fn news_row_marks_the_filing_itself() {
    let (mut app, _cmds) = empty_app_with_cmds(vec!["NVDA".into()]);
    app.view_idx = ui::view_index(ui::ViewId::News);
    let mut filing = article(
        "Results of Operations and Financial Condition",
        "NVDA",
        9,
        "positive",
    );
    filing.original.source_domain = "sec.gov".into();
    filing.original.source = "SEC EDGAR 8-K".into();
    let coverage = article("Nvidia beats again, says the street", "NVDA", 8, "positive");
    head_fetch(
        &mut app,
        "NVDA",
        vec![filing, coverage],
        Some(crate::config::DEFAULT_NEWS_MIN_SCORE),
    );
    let screen = render_sized(&mut app, 110, 32);
    assert!(screen.contains("8-K"), "screen:\n{screen}");
    assert!(
        screen.contains("earnings"),
        "coverage keeps the category cell"
    );
}

/// The figure columns follow the data: a filing that states no prior
/// periods prints none, and the name column never starves.
#[test]
fn earnings_metric_columns_follow_the_data() {
    let full: alphai::TickerEarnings = earnings_data("NVDA", "2026-11-17", FULL_METRICS);
    let metrics = &full.latest().unwrap().report().key_metrics;
    let wide = ui::earnings::metric_columns(metrics, 108);
    assert!(
        wide.cells.iter().all(|w| *w > 0),
        "every column has data: {wide:?}"
    );
    let narrow = ui::earnings::metric_columns(metrics, 78);
    assert!(
        narrow.cells.iter().all(|w| *w > 0),
        "80 columns still fits the full table: {narrow:?}"
    );
    assert!(narrow.name >= 18, "the name column starved: {narrow:?}");

    // A 6-K with nothing to compare against: only the value column survives.
    let bare: alphai::TickerEarnings = earnings_data(
        "TSM",
        "",
        r#"{"name": "Second quarter consolidated revenue", "value": "NT$1,270.38 billion",
            "basis": "other", "prior_year": null, "prior_quarter": null,
            "yoy_change": null, "qoq_change": null}"#,
    );
    let cols = ui::earnings::metric_columns(&bare.latest().unwrap().report().key_metrics, 108);
    assert!(cols.cells[0] > 0, "the value column never drops");
    assert!(
        cols.cells[1..].iter().all(|w| *w == 0),
        "empty columns still took space: {cols:?}"
    );

    // A wide terminal must not push the figures half a screen away from the
    // name they belong to: the table is as wide as its content.
    let longest = metrics
        .iter()
        .map(|m| m.name.chars().count())
        .max()
        .unwrap();
    let roomy = ui::earnings::metric_columns(metrics, 250);
    assert_eq!(roomy.name, longest, "the name column stretched: {roomy:?}");

    // Squeezed hard, the prior periods go first and the value stays.
    let cols = ui::earnings::metric_columns(metrics, 40);
    assert_eq!(cols.cells[1], 0, "prior Q outlived the squeeze: {cols:?}");
    assert_eq!(cols.cells[2], 0, "prior Y outlived the squeeze: {cols:?}");
    assert!(cols.cells[0] > 0, "the value column dropped: {cols:?}");
}

/// A fixed moment inside the regular session: the rail's countdown changes
/// its own width, so the ladder is only measurable at a known instant.
/// Thursday 10 September 2026, 17:30 in New York: after the bell, inside
/// the post session.
fn post_market_moment() -> chrono::DateTime<chrono::Utc> {
    chrono::NaiveDate::from_ymd_opt(2026, 9, 10)
        .unwrap()
        .and_hms_opt(21, 30, 0)
        .unwrap()
        .and_utc()
}

fn market_open_moment() -> chrono::DateTime<chrono::Utc> {
    // Thursday 10 September 2026, 09:45 in New York.
    chrono::NaiveDate::from_ymd_opt(2026, 9, 10)
        .unwrap()
        .and_hms_opt(13, 45, 0)
        .unwrap()
        .and_utc()
}

/// The rail exists for the views with no price of their own (News,
/// Insider, Earnings), so it has to survive every view, not just the ones
/// built around a quote.
#[test]
fn quote_rail_shows_the_selected_quote_in_every_view() {
    let mut app = fake_app();
    for id in [
        ui::ViewId::Split,
        ui::ViewId::News,
        ui::ViewId::Table,
        ui::ViewId::Chart,
        ui::ViewId::Insider,
        ui::ViewId::Earnings,
    ] {
        app.view_idx = ui::view_index(id);
        let screen = render_sized(&mut app, 120, 30);
        let rail = screen.lines().nth(1).unwrap_or_default();
        assert!(
            rail.contains("AAPL") && rail.contains("214.50"),
            "{id:?} lost the quote rail:\n{screen}"
        );
    }
}

/// Zones go in priority order and a zone that does not fit is skipped, not
/// truncated: the symbol and price survive to the narrowest terminal, and
/// a cheap zone still lands when an expensive one in front of it cannot.
#[test]
fn quote_rail_drops_zones_as_the_terminal_narrows() {
    let app = fake_app();
    let now = market_open_moment();
    let at = |w: u16| ui::rail::text(&ui::rail::line(&app, w, now));

    let wide = at(160);
    for part in [
        "AAPL",
        "214.50",
        "USD",
        "+14.50",
        "+7.25%",
        "● live",
        "timing varies",
        "199.60",
        "214.80",
        "MSFT",
    ] {
        assert!(wide.contains(part), "wide rail lost {part}: {wide}");
    }
    for width in 12..160 {
        assert!(ui::rail::line(&app, width, now).width() <= width as usize);
    }
    // A current price's provenance yields to the session; peers, ranges
    // and sparklines go first.
    let narrow = at(60);
    assert!(narrow.contains("● live"), "{narrow}");
    assert!(!narrow.contains("timing varies"), "{narrow}");
    assert!(
        !narrow.contains("MSFT") && !narrow.contains("├"),
        "{narrow}"
    );
    // At narrow widths the countdown goes before the badge.
    assert!(!at(45).contains("closes in"), "{}", at(45));
    assert!(at(45).contains("● live"), "{}", at(45));
    assert!(!at(25).contains("+14.50"), "{}", at(25));
    assert!(at(25).contains("+7.25%"), "{}", at(25));
    assert!(at(21).contains("+7.25%"), "{}", at(21));
    // Nothing left to drop: the symbol and its price are never cut.
    assert_eq!(at(12).trim(), "AAPL 214.50");
    assert!(at(12).chars().count() <= 12, "{}", at(12));
}

/// A price whose trade is old during the session says so ahead of the
/// session badge, in the warning color; a current one keeps its source at
/// the end, in the faint tier.
#[test]
fn quote_rail_puts_a_stale_price_up_front() {
    let mut app = fake_app();
    let now = market_open_moment();
    let quote = &mut app.data.get_mut("AAPL").unwrap().quote;
    quote.timing.regular = Some(now.timestamp() - 3_600);
    let line = ui::rail::line(&app, 160, now);
    let text = ui::rail::text(&line);
    let source = text
        .find("timing varies")
        .unwrap_or_else(|| panic!("{text}"));
    let badge = text.find("● live").unwrap_or_else(|| panic!("{text}"));
    assert!(source < badge, "{text}");
    let span = line
        .spans
        .iter()
        .find(|s| s.content.contains("timing varies"))
        .unwrap();
    assert_eq!(span.style.fg, Some(app.theme.warn));

    app.data.get_mut("AAPL").unwrap().quote.timing.regular = Some(now.timestamp() - 60);
    let text = ui::rail::text(&ui::rail::line(&app, 160, now));
    let source = text
        .find("timing varies")
        .unwrap_or_else(|| panic!("{text}"));
    let badge = text.find("● live").unwrap();
    assert!(badge < source, "{text}");
}

/// Zones sit between thin rules and nothing inside a zone is wider than
/// the gap around it: the price, its move and the badges read as groups.
#[test]
fn quote_rail_separates_zones_with_rules() {
    let app = fake_app();
    let now = market_open_moment();
    let text = ui::rail::text(&ui::rail::line(&app, 160, now));
    assert!(text.starts_with(" AAPL 214.50 USD"), "{text}");
    assert!(text.contains(" │ ▲ +14.50 +7.25%"), "{text}");
    assert!(text.contains(" │ ● live · closes in"), "{text}");
    assert!(!text.contains("quote"), "{text}");
}

/// Crypto has no opening bell, and a source that is real time says nothing
/// about a delay.
#[test]
fn quote_rail_badges_crypto_and_realtime_sources() {
    let mut app = empty_app(vec!["BTC-USD".into()]);
    app.source_delay = None;
    app.data.insert(
        "BTC-USD".into(),
        TickerData {
            quote: plain_quote("BTC-USD", 64_000.0, Some(63_000.0), Some("USD")),
            candles: vec![Candle {
                feed: Default::default(),
                ts: 1_700_000_000,
                open: 63_500.0,
                high: 64_200.0,
                low: 63_100.0,
                close: 64_000.0,
                volume: None,
            }],
        },
    );
    let rail = ui::rail::text(&ui::rail::line(&app, 120, market_open_moment()));
    assert!(rail.contains("24/7"), "{rail}");
    assert!(!rail.contains("live"), "{rail}");
    assert!(!rail.contains("delayed"), "{rail}");
}

/// The reason the rail carries an extended zone at all: after the bell the
/// headline price is frozen at the close, so the move a filing caused is
/// only visible if the late print gets its own zone.
#[test]
fn quote_rail_shows_the_after_hours_print() {
    let mut app = empty_app(vec!["AAPL".into()]);
    app.source_delay = None;
    let mut quote = plain_quote("AAPL", 315.34, Some(316.22), Some("USD"));
    quote.extended = Some(316.90);
    app.data.insert(
        "AAPL".into(),
        TickerData {
            quote,
            candles: vec![Candle {
                feed: Default::default(),
                ts: 1_700_000_000,
                open: 315.0,
                high: 319.15,
                low: 309.9,
                close: 315.34,
                volume: None,
            }],
        },
    );
    let rail = ui::rail::text(&ui::rail::line(&app, 120, post_market_moment()));
    // Measured against the close, not the previous one: the day was down
    // 0.28% while the after-hours print is up 0.49%, and the zone has to
    // report the second number without disturbing the first.
    assert!(rail.contains("AH"), "{rail}");
    assert!(rail.contains("316.90"), "{rail}");
    assert!(rail.contains("+0.49%"), "{rail}");
    assert!(rail.contains("-0.28%"), "{rail}");
}

/// During the regular session the two prices are the same trade, so the
/// zone must not claim a zero move.
#[test]
fn quote_rail_hides_the_extended_zone_during_the_session() {
    let mut app = empty_app(vec!["AAPL".into()]);
    let mut quote = plain_quote("AAPL", 315.34, Some(316.22), Some("USD"));
    quote.extended = Some(315.34);
    app.data.insert(
        "AAPL".into(),
        TickerData {
            quote,
            candles: Vec::new(),
        },
    );
    let rail = ui::rail::text(&ui::rail::line(&app, 120, market_open_moment()));
    assert!(!rail.contains("AH"), "{rail}");
    assert!(!rail.contains("PRE"), "{rail}");
}

/// A ticker still loading, and one the source rejected, both have to read
/// as themselves rather than as a blank rail.
#[test]
fn quote_rail_says_when_a_ticker_has_no_price() {
    let mut app = empty_app(vec!["AAPL".into()]);
    let now = market_open_moment();
    assert!(ui::rail::text(&ui::rail::line(&app, 80, now)).contains('…'));
    app.errors.insert("AAPL".into(), "429 rate limited".into());
    assert!(ui::rail::text(&ui::rail::line(&app, 80, now)).contains("error"));
}

/// Moving the watchlist selection moves the rail: that is what makes ← →
/// between tickers something other than a blind jump.
#[test]
fn quote_rail_follows_the_selection() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Table);
    assert!(
        render_sized(&mut app, 100, 20)
            .lines()
            .nth(1)
            .unwrap()
            .contains("AAPL")
    );
    press(&mut app, KeyCode::Down);
    let screen = render_sized(&mut app, 100, 20);
    let rail = screen.lines().nth(1).unwrap();
    assert!(rail.contains("MSFT") && rail.contains("414.50"), "{screen}");
}

/// The row is worth more to a list than to a quote on a terminal this
/// short, and `[ui] quote_rail = false` gives it back on any terminal.
#[test]
fn quote_rail_yields_its_row_when_it_should() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Table);
    let short = render_sized(&mut app, 100, ui::rail::MIN_HEIGHT - 1);
    assert!(
        short.lines().nth(1).unwrap().starts_with("╭"),
        "the rail kept its row on a short terminal:\n{short}"
    );
    app.show_rail = false;
    let off = render_sized(&mut app, 100, 20);
    assert!(
        off.lines().nth(1).unwrap().starts_with("╭"),
        "the rail ignored [ui] quote_rail = false:\n{off}"
    );
}

/// Bare mode is two rows of chrome handed to the view: nothing else moves,
/// and the rail stays because it is the only thing naming the ticker once
/// the header is gone.
#[test]
fn bare_mode_gives_the_chrome_rows_to_the_view() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Table);
    let full = render_sized(&mut app, 100, 20);
    assert!(full.lines().next().unwrap().contains("alphai-tui"));
    assert!(full.lines().last().unwrap().contains("quit"));

    app.bare = true;
    let bare = render_sized(&mut app, 100, 20);
    let first = bare.lines().next().unwrap();
    let last = bare.lines().last().unwrap();
    assert!(!first.contains("alphai-tui"), "header survived:\n{bare}");
    assert!(first.contains("AAPL"), "the rail went with it:\n{bare}");
    assert!(!last.contains("quit"), "footer survived:\n{bare}");
    // The panel now reaches the last row: both rows went to the view.
    assert!(last.starts_with("╰"), "the view did not grow:\n{bare}");
    let rows = |screen: &str| screen.lines().filter(|l| l.contains("│")).count();
    assert_eq!(rows(&bare), rows(&full) + 2, "{bare}");
}

/// The key toggles it both ways, from either starting state.
#[test]
fn z_toggles_bare_mode() {
    let mut app = fake_app();
    assert!(!app.bare);
    press(&mut app, KeyCode::Char('z'));
    assert!(app.bare);
    assert!(!render_sized(&mut app, 100, 20).contains("alphai-tui"));
    press(&mut app, KeyCode::Char('z'));
    assert!(!app.bare);
    assert!(render_sized(&mut app, 100, 20).contains("alphai-tui"));
}

/// `fake_app` with holdings: 10 AAPL bought at 180 (now 214.50, so up
/// 345.00 and 19.17%) and 3 MSFT bought at 500 (now 414.50, so down
/// 256.50 and 17.10%). Every figure below is distinct, so an assertion
/// cannot pass by matching the wrong column.
fn held_app() -> App {
    let mut app = fake_app();
    app.positions = vec![
        Position {
            symbol: "AAPL".into(),
            qty: 10.0,
            avg_price: 180.0,
        },
        Position {
            symbol: "MSFT".into(),
            qty: 3.0,
            avg_price: 500.0,
        },
    ];
    app
}

fn portfolio_screen(app: &mut App) -> String {
    app.view_idx = ui::view_index(ui::ViewId::Portfolio);
    render_sized(app, 120, 20)
}

#[test]
fn portfolio_view_values_every_holding_and_totals_them() {
    let mut app = held_app();
    let screen = portfolio_screen(&mut app);
    assert!(screen.contains("Portfolio"), "screen:\n{screen}");
    assert!(screen.contains("2,145.00"), "AAPL value, screen:\n{screen}");
    assert!(screen.contains("+345.00"), "AAPL P&L, screen:\n{screen}");
    assert!(
        screen.contains("+19.17%"),
        "AAPL percent, screen:\n{screen}"
    );
    assert!(screen.contains("-256.50"), "MSFT P&L, screen:\n{screen}");
    assert!(
        screen.contains("-17.10%"),
        "MSFT percent, screen:\n{screen}"
    );
    assert!(screen.contains("Total"), "screen:\n{screen}");
    assert!(
        screen.contains("3,388.50"),
        "total value, screen:\n{screen}"
    );
    assert!(screen.contains("+88.50"), "total P&L, screen:\n{screen}");
    assert!(screen.contains("cost 3,300.00"), "basis, screen:\n{screen}");
}

#[test]
fn mixed_portfolio_uses_entry_prices_for_total_and_closes_for_today() {
    let mut app = held_app();
    app.positions[0].qty = 100.0;
    app.positions[1].qty = -90.0;
    for pos in &mut app.positions {
        pos.avg_price = 80.0;
        app.data.get_mut(&pos.symbol).unwrap().quote =
            plain_quote(&pos.symbol, 101.0, Some(100.0), Some("USD"));
    }

    // P&L is 210 on 15,200 at entry. Today's move is 10 on 19,000.
    let screen = portfolio_screen(&mut app);
    let total = screen.lines().find(|line| line.contains("Total")).unwrap();
    assert!(
        total.contains("+210.00") && total.contains("+1.38%"),
        "{total}"
    );

    app.view_idx = ui::view_index(ui::ViewId::Summary);
    let summary = render_sized(&mut app, 180, 30);
    assert!(
        summary.contains("portfolio today +10.00 (+0.05%)"),
        "{summary}"
    );
}

fn premarket_holding() -> App {
    let mut app = empty_app(vec!["CRWV".into()]);
    app.positions = vec![Position {
        symbol: "CRWV".into(),
        qty: 300.0,
        avg_price: 90.26,
    }];
    let mut quote = plain_quote("CRWV", 89.12, Some(94.94), Some("USD"));
    quote.extended = Some(91.28);
    app.data.insert(
        "CRWV".into(),
        TickerData {
            quote,
            candles: vec![],
        },
    );
    app
}

#[test]
fn portfolio_prices_premarket_even_with_extended_candles_disabled() {
    let mut app = premarket_holding();
    assert_eq!(app.sessions, Sessions::Regular);
    let now = "2026-09-11T10:30:00Z".parse().unwrap();
    let mut terminal = Terminal::new(TestBackend::new(120, 20)).unwrap();
    terminal
        .draw(|f| ui::portfolio::render_portfolio_at(f, f.area(), &mut app, now))
        .unwrap();
    let screen: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(screen.contains("91.28*"), "{screen}");
    assert_eq!(
        screen.matches("27,384.00").count(),
        2,
        "row and total: {screen}"
    );
    assert_eq!(
        screen.matches("+306.00").count(),
        2,
        "row and total: {screen}"
    );
    assert_eq!(
        screen.matches("+648.00").count(),
        2,
        "premarket day and total: {screen}"
    );
    assert!(screen.contains("+1.13%"), "{screen}");
    assert!(screen.contains("* pre/after-hours"), "{screen}");

    app.data.get_mut("CRWV").unwrap().quote.extended = None;
    let screen = portfolio_screen(&mut app);
    assert!(screen.contains("26,736.00"), "{screen}");
    assert!(screen.contains("-342.00"), "{screen}");
    assert!(!screen.contains("pre/after-hours"), "{screen}");
}

#[test]
fn the_rail_and_watchlist_use_the_portfolios_extended_valuation() {
    let mut app = premarket_holding();
    let now = "2026-09-11T10:30:00Z".parse().unwrap();
    let rail = ui::rail::text(&ui::rail::line(&app, 180, now));
    assert!(rail.contains("PRE 91.28"), "{rail}");
    assert!(
        rail.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .contains("×300 +306.00 +1.13%"),
        "{rail}"
    );
    app.view_idx = ui::view_index(ui::ViewId::Table);
    let screen = render_sized(&mut app, 180, 20);
    let body = panels(&screen);
    assert!(body.contains("89.12"), "regular quote: {body}");
    assert!(body.contains("27,384.00"), "holding value: {body}");
    assert!(body.contains("+306.00"), "holding P&L: {body}");
}

/// The view is in the tab cycle whether or not anything is held, so the
/// empty screen has to teach both ways of filling it.
#[test]
fn portfolio_view_says_how_to_start_when_nothing_is_held() {
    let mut app = fake_app();
    let screen = portfolio_screen(&mut app);
    assert!(screen.contains("Nothing held yet"), "screen:\n{screen}");
    assert!(screen.contains("[[positions]]"), "screen:\n{screen}");
    assert!(screen.contains("avg_price"), "screen:\n{screen}");
}

/// A holding with no price yet is not worth zero. It says so, and the
/// totals count how many rows they actually cover.
#[test]
fn portfolio_marks_the_rows_that_have_no_price_yet() {
    let mut app = held_app();
    app.positions.push(Position {
        symbol: "DDOG".into(),
        qty: 4.0,
        avg_price: 100.0,
    });
    let screen = portfolio_screen(&mut app);
    assert!(screen.contains("DDOG"), "screen:\n{screen}");
    assert!(screen.contains("2/3 priced"), "screen:\n{screen}");
    // The basis of the unpriced row stays out of the total as well, or the
    // percentage would read as a 100% loss on money that is fine.
    assert!(screen.contains("cost 3,300.00"), "screen:\n{screen}");
}

/// There is no currency conversion in this app, so a total that spans two
/// of them has to say what it is instead of looking exact.
#[test]
fn portfolio_admits_when_the_total_mixes_currencies() {
    let mut app = held_app();
    let screen = portfolio_screen(&mut app);
    assert!(!screen.contains("mixed currencies"), "screen:\n{screen}");
    app.data.get_mut("MSFT").unwrap().quote.currency = Some("EUR".into());
    let screen = portfolio_screen(&mut app);
    assert!(screen.contains("mixed currencies"), "screen:\n{screen}");
}

/// Narrow terminals lose whole columns, least useful first, and never a
/// half-printed number.
#[test]
fn portfolio_drops_columns_before_it_squeezes_them() {
    let mut app = held_app();
    app.view_idx = ui::view_index(ui::ViewId::Portfolio);
    let wide = render_sized(&mut app, 120, 20);
    assert!(wide.contains("Wt%"), "screen:\n{wide}");
    assert!(wide.contains("Avg"), "screen:\n{wide}");

    let narrow = render_sized(&mut app, 46, 20);
    assert!(narrow.contains("P&L%"), "the percentage stays:\n{narrow}");
    assert!(narrow.contains("+19.17%"), "screen:\n{narrow}");
    assert!(!narrow.contains("Wt%"), "weight should be gone:\n{narrow}");
    assert!(!narrow.contains("Avg"), "average should be gone:\n{narrow}");
}

/// The rail sits above every view, so the cursor and the rail must quote
/// the same ticker; moving the portfolio cursor therefore moves the
/// watchlist cursor with it.
#[test]
fn the_portfolio_cursor_pulls_the_watchlist_cursor_along() {
    let mut app = held_app();
    app.view_idx = ui::view_index(ui::ViewId::Portfolio);
    assert_eq!(app.portfolio_selected, 0);
    press(&mut app, KeyCode::Down);
    assert_eq!(app.portfolio_selected, 1);
    assert_eq!(app.selected_symbol(), "MSFT");
    press(&mut app, KeyCode::Up);
    assert_eq!(app.portfolio_selected, 0);
    assert_eq!(app.selected_symbol(), "AAPL");
}

#[test]
fn portfolio_focus_drives_the_visible_ticker_and_its_requests() {
    let (mut app, mut cmds) = empty_app_with_cmds(vec!["AAPL".into(), "MSFT".into()]);
    app.positions = held_app().positions;
    app.positions.push(Position {
        symbol: "AMD".into(),
        qty: 6.0,
        avg_price: 90.0,
    });
    cache_empty_calendar(&mut app);
    press(&mut app, KeyCode::Char('8'));
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Down);
    assert_eq!(app.focused_symbol(), "AMD");
    press(&mut app, KeyCode::Char('2'));
    assert_eq!(app.news_cache_key(), "AMD");
    app.ensure_alphai_data();
    assert!(matches!(cmds.try_recv(), Ok(alphai::Cmd::FetchNews {
        symbol: Some(s), ..
    }) if s == "AMD"));
    press(&mut app, KeyCode::Char('5'));
    app.ensure_alphai_data();
    assert!(matches!(cmds.try_recv(), Ok(alphai::Cmd::FetchInsider {
        symbol, ..
    }) if symbol == "AMD"));
    press(&mut app, KeyCode::Tab);
    assert_eq!(app.earnings_symbol(), "AMD");
    app.ensure_alphai_data();
    assert!(matches!(cmds.try_recv(), Ok(alphai::Cmd::FetchEarnings {
        symbol, cache_symbol
    }) if symbol == "AMD" && cache_symbol == "AMD"));
    press(&mut app, KeyCode::Char('4'));
    assert_eq!(app.selected_symbol(), "AMD");
    press(&mut app, KeyCode::Char('d'));
    assert_eq!(app.symbols, ["AAPL", "MSFT"]);
    assert!(app.config.watchlist.is_empty());
    press(&mut app, KeyCode::Down);
    assert_eq!(app.selected_symbol(), "MSFT");
    assert!(cmds.try_recv().is_err());
}

#[test]
fn portfolio_focus_takes_the_first_row_without_a_cursor_move() {
    for symbol in ["MSFT", "AMD"] {
        for key in ['1', '2', '4', '5', '6'] {
            let mut app = fake_app();
            app.positions = vec![Position {
                symbol: symbol.into(),
                qty: 1.0,
                avg_price: 100.0,
            }];
            press(&mut app, KeyCode::Char('8'));
            press(&mut app, KeyCode::Char(key));
            assert_eq!(app.focused_symbol(), symbol, "view {key}");
            press(&mut app, KeyCode::Char('3'));
            assert_eq!(
                app.selected_symbol(),
                if symbol == "AMD" { "AAPL" } else { "MSFT" }
            );
        }
    }
}

#[test]
fn portfolio_focus_ends_on_explicit_selection_or_closing_a_holding() {
    let mut app = held_app();
    app.positions[0].symbol = "AMD".into();
    press(&mut app, KeyCode::Char('8'));
    press(&mut app, KeyCode::Char('d'));
    assert_eq!(app.symbols, ["AAPL", "MSFT"], "no unrelated removal");
    press(&mut app, KeyCode::Char('6'));
    assert_eq!(app.earnings_symbol(), "AMD");
    // Choose the watchlist row at the remembered index.
    press(&mut app, KeyCode::Char('/'));
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.earnings_symbol(), "AAPL");
    press(&mut app, KeyCode::Char('8'));
    press(&mut app, KeyCode::Char('2'));
    press(&mut app, KeyCode::Char('p'));
    assert_eq!(app.prompt.target, "AMD");
    app.prompt.input.clear();
    press(&mut app, KeyCode::Enter);
    assert!(app.position("AMD").is_none());
    assert_eq!(app.news_cache_key(), "AAPL");
    assert_eq!(app.polled_symbols(), ["AAPL", "MSFT"]);
}

/// Holdings off the watchlist are polled too: a row that cannot be priced
/// cannot be valued either.
#[test]
fn holdings_off_the_watchlist_are_still_polled() {
    let mut app = empty_app(vec!["AAPL".into()]);
    app.positions = vec![Position {
        symbol: "DDOG".into(),
        qty: 4.0,
        avg_price: 100.0,
    }];
    assert_eq!(
        app.polled_symbols(),
        vec!["AAPL".to_string(), "DDOG".into()]
    );
}

/// The watchlist table stays as it was for anyone who holds nothing, and
/// grows two columns for anyone who does. A watched-only row leaves them
/// blank rather than printing a dash, like the extended column does.
#[test]
fn the_table_prices_holdings_only_when_there_are_any() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Table);
    let screen = render_sized(&mut app, 120, 20);
    assert!(!screen.contains("Value"), "screen:\n{screen}");

    app.positions = vec![Position {
        symbol: "AAPL".into(),
        qty: 10.0,
        avg_price: 180.0,
    }];
    let screen = render_sized(&mut app, 120, 20);
    assert!(screen.contains("Value"), "screen:\n{screen}");
    assert!(screen.contains("2,145.00"), "screen:\n{screen}");
    assert!(screen.contains("+345.00"), "screen:\n{screen}");
    let msft = screen
        .lines()
        .find(|l| l.contains("MSFT"))
        .expect("a MSFT row");
    assert!(!msft.contains('—'), "watched-only row dashed: {msft}");
}

/// The holder's own number, in every view, ahead of the session badge.
#[test]
fn the_rail_carries_the_position_of_the_selected_ticker() {
    let mut app = held_app();
    app.source_delay = None;
    let rail = ui::rail::text(&ui::rail::line(&app, 130, market_open_moment()));
    assert!(rail.contains("×10"), "{rail}");
    assert!(rail.contains("+345.00"), "{rail}");
    assert!(rail.contains("+19.17%"), "{rail}");

    app.positions.clear();
    let rail = ui::rail::text(&ui::rail::line(&app, 130, market_open_moment()));
    assert!(!rail.contains("+345.00"), "{rail}");
}

/// A position typed into the prompt is user data, not a display
/// preference: it reaches the config file on Enter rather than waiting for
/// Save in the settings screen.
#[test]
fn the_position_prompt_writes_the_config_straight_away() {
    let dir = std::env::temp_dir().join(format!("alphai-tui-positions-{}", std::process::id()));
    let path = dir.join("config.toml");
    let _ = std::fs::remove_dir_all(&dir);
    let mut app = fake_app();
    app.config_path = Some(path.clone());

    press(&mut app, KeyCode::Char('p'));
    assert!(app.prompt.open, "the prompt did not open");
    for c in "10 180".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    press(&mut app, KeyCode::Enter);
    assert!(!app.prompt.open, "error: {:?}", app.prompt.error);
    assert_eq!(app.positions.len(), 1);
    assert_eq!(app.positions[0].symbol, "AAPL");
    assert_eq!(app.positions[0].qty, 10.0);

    let written = std::fs::read_to_string(&path).unwrap();
    assert!(written.contains("[[positions]]"), "file:\n{written}");
    assert!(written.contains("AAPL"), "file:\n{written}");
    // The live watchlist is the settings screen's business, not this
    // keypress's: the file keeps the empty list it was loaded with.
    assert!(written.contains("watchlist = []"), "file:\n{written}");
    assert!(!written.contains("MSFT"), "file:\n{written}");

    // Reopening prefills what is held, and an emptied line clears it.
    press(&mut app, KeyCode::Char('p'));
    assert_eq!(app.prompt.input, "10 180");
    for _ in 0..app.prompt.input.len() {
        press(&mut app, KeyCode::Backspace);
    }
    press(&mut app, KeyCode::Enter);
    assert!(app.positions.is_empty(), "the holding was not cleared");
    let written = std::fs::read_to_string(&path).unwrap();
    assert!(!written.contains("[[positions]]"), "file:\n{written}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The prompt swallows every key, or a line with a bound letter in it
/// could not be typed; the numbers a position needs are no different.
#[test]
fn the_position_prompt_swallows_the_keys_it_needs() {
    let mut app = fake_app();
    press(&mut app, KeyCode::Char('p'));
    for c in "nvda -2.5 1,204.50".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    assert_eq!(app.prompt.input, "nvda -2.5 1,204.50");
    press(&mut app, KeyCode::Enter);
    assert!(!app.prompt.open, "error: {:?}", app.prompt.error);
    let held = app.position("NVDA").expect("a short position");
    assert_eq!(held.qty, -2.5);
    assert_eq!(held.avg_price, 1204.5);
}

/// A line the parser cannot read keeps the prompt open with the reason,
/// the way a duplicate ticker does.
#[test]
fn the_position_prompt_keeps_a_bad_line_on_screen() {
    let mut app = fake_app();
    press(&mut app, KeyCode::Char('p'));
    for c in "twelve 180".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    press(&mut app, KeyCode::Enter);
    assert!(app.prompt.open, "the prompt closed on a bad line");
    assert!(app.prompt.error.is_some());
    assert!(app.positions.is_empty());
}

/// A modified key is a gesture, not text: ctrl-h used to arrive as a plain
/// "h" and land in the middle of a typed quantity. Ctrl-U clears the line,
/// which the prefilled position prompt needs often.
#[test]
fn the_prompt_ignores_modified_keys_and_clears_on_ctrl_u() {
    use crossterm::event::KeyModifiers;

    let mut app = held_app();
    press(&mut app, KeyCode::Char('p'));
    assert_eq!(app.prompt.input, "10 180");
    app.handle_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::CONTROL));
    assert_eq!(app.prompt.input, "10 180", "a ctrl key was typed in");

    app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    assert_eq!(app.prompt.input, "");
    for c in "4 150".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    press(&mut app, KeyCode::Enter);
    let held = app.position("AAPL").expect("the holding");
    assert_eq!(held.qty, 4.0);
    assert_eq!(held.avg_price, 150.0);
}

/// A ticker added or removed with `a` and `d` is the reader's data, like a
/// holding: it reaches the config file straight away.
#[test]
fn a_and_d_write_the_watchlist_straight_away() {
    let dir = std::env::temp_dir().join(format!("alphai-tui-watchlist-{}", std::process::id()));
    let path = dir.join("config.toml");
    let _ = std::fs::remove_dir_all(&dir);
    let mut app = fake_app();
    app.config_path = Some(path.clone());

    press(&mut app, KeyCode::Char('a'));
    for c in "nvda".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    press(&mut app, KeyCode::Enter);
    assert!(!app.prompt.open, "error: {:?}", app.prompt.error);
    let saved = || {
        let raw = std::fs::read_to_string(&path).unwrap();
        toml::from_str::<Config>(&raw).unwrap().watchlist
    };
    assert_eq!(saved(), vec!["AAPL", "MSFT", "NVDA"]);

    press(&mut app, KeyCode::Char('d'));
    assert_eq!(saved(), vec!["AAPL", "MSFT"]);
    assert!(app.notice.is_none(), "{:?}", app.notice);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `alphai-tui TSLA` is a look at one ticker, not a new watchlist: a
/// keypress in that session must not replace the saved list. It still
/// saves the ticker it adds or drops, one ticker at a time: someone who
/// always starts the app on the same tickers lost every one they added.
#[test]
fn tickers_from_the_command_line_leave_the_saved_watchlist_alone() {
    let saved: Vec<String> = vec!["aapl".into(), "MSFT".into()];
    assert!(crate::app::watchlist_is_saved(&[], &["TSLA".into()]));
    assert!(crate::app::watchlist_is_saved(
        &saved,
        &["AAPL".into(), "MSFT".into()]
    ));
    assert!(!crate::app::watchlist_is_saved(&saved, &["TSLA".into()]));

    let dir = std::env::temp_dir().join(format!("alphai-tui-cli-list-{}", std::process::id()));
    let path = dir.join("config.toml");
    let _ = std::fs::remove_dir_all(&dir);
    // The file keeps TSLA and ORCL; this session runs on AAPL and MSFT
    // from the command line.
    let file = Config {
        watchlist: vec!["TSLA".into(), "ORCL".into()],
        ..Config::default()
    };
    crate::config::save_to(&path, &file).unwrap();
    let on_disk = || crate::config::load_from(&path).unwrap().unwrap().watchlist;
    let mut app = fake_app();
    app.config_path = Some(path.clone());
    app.config.watchlist = file.watchlist.clone();
    app.watchlist_saved = false;

    press(&mut app, KeyCode::Char('a'));
    for c in "NVDA".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.symbols, vec!["AAPL", "MSFT", "NVDA"]);
    assert_eq!(on_disk(), ["TSLA", "ORCL", "NVDA"], "only NVDA joins");
    assert!(app.notice.is_none(), "{:?}", app.notice);
    // A second one too, not just the last.
    press(&mut app, KeyCode::Char('a'));
    for c in "AMD".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    press(&mut app, KeyCode::Enter);
    assert_eq!(on_disk(), ["TSLA", "ORCL", "NVDA", "AMD"]);
    // Dropping a ticker the file keeps drops it there; one it does not
    // keep changes nothing.
    app.selected = 0;
    press(&mut app, KeyCode::Char('d'));
    assert_eq!(on_disk(), ["TSLA", "ORCL", "NVDA", "AMD"]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Two panes on one config: each keypress save applies its own change to
/// the file as it is now, so what the other pane wrote since this one
/// started stays. Save in the settings screen writes the screen, but the
/// holdings are not on it, so it keeps the ones on disk.
#[test]
fn keypress_saves_keep_what_another_pane_wrote() {
    let dir = std::env::temp_dir().join(format!("alphai-tui-two-panes-{}", std::process::id()));
    let path = dir.join("config.toml");
    let _ = std::fs::remove_dir_all(&dir);
    let mut app = fake_app();
    app.config_path = Some(path.clone());
    // This pane started on an empty config; the other one saved since.
    let mut other = Config {
        watchlist: vec!["AAPL".into(), "MSFT".into(), "TSLA".into()],
        keys: std::collections::BTreeMap::from([("alphai".into(), "ak_live_other".into())]),
        ..Config::default()
    };
    other.set_position(&Position {
        symbol: "TSLA".into(),
        qty: 3.0,
        avg_price: 250.0,
    });
    crate::config::save_to(&path, &other).unwrap();
    let on_disk = || crate::config::load_from(&path).unwrap().unwrap();
    let held = |cfg: &Config| -> Vec<String> {
        crate::config::resolve(cfg, None)
            .0
            .positions
            .into_iter()
            .map(|p| p.symbol)
            .collect()
    };

    press(&mut app, KeyCode::Char('p'));
    for c in "10 180".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    press(&mut app, KeyCode::Enter);
    assert!(!app.prompt.open, "error: {:?}", app.prompt.error);
    assert_eq!(held(&on_disk()), ["TSLA", "AAPL"]);
    assert_eq!(
        on_disk().keys.get("alphai").map(String::as_str),
        Some("ak_live_other")
    );

    press(&mut app, KeyCode::Char('a'));
    for c in "nvda".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    press(&mut app, KeyCode::Enter);
    assert_eq!(on_disk().watchlist, ["AAPL", "MSFT", "TSLA", "NVDA"]);
    press(&mut app, KeyCode::Char('d'));
    assert_eq!(on_disk().watchlist, ["AAPL", "MSFT", "TSLA"]);
    assert_eq!(held(&on_disk()), ["TSLA", "AAPL"]);
    assert!(app.notice.is_none(), "{:?}", app.notice);

    let mut later = on_disk();
    later.set_position(&Position {
        symbol: "MSFT".into(),
        qty: 1.0,
        avg_price: 400.0,
    });
    crate::config::save_to(&path, &later).unwrap();
    press(&mut app, KeyCode::Char('s'));
    while !matches!(settings_rows()[app.settings.cursor], SettingsRow::Save) {
        press(&mut app, KeyCode::Down);
    }
    press(&mut app, KeyCode::Enter);
    assert!(!app.settings.open, "{:?}", app.settings.message);
    assert_eq!(held(&on_disk()), ["TSLA", "AAPL", "MSFT"]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Two panes on one config, and Save in the settings screen of the pane
/// that started first: the ticker the other pane added since is the
/// reader's data, like a holding, and Save keeps it rather than writing
/// this pane's older list over it.
#[test]
fn settings_save_keeps_the_tickers_another_pane_added() {
    let dir = std::env::temp_dir().join(format!("alphai-tui-save-list-{}", std::process::id()));
    let path = dir.join("config.toml");
    let _ = std::fs::remove_dir_all(&dir);
    let mut app = fake_app();
    app.config_path = Some(path.clone());
    // Both panes started on AAPL and MSFT; the other one then added AMD.
    app.config.watchlist = vec!["AAPL".into(), "MSFT".into()];
    let other = Config {
        watchlist: vec!["AAPL".into(), "MSFT".into(), "AMD".into()],
        ..Config::default()
    };
    crate::config::save_to(&path, &other).unwrap();
    let on_disk = || crate::config::load_from(&path).unwrap().unwrap();

    // This pane adds its own ticker, then saves the settings.
    press(&mut app, KeyCode::Char('a'));
    for c in "nvda".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    press(&mut app, KeyCode::Enter);
    assert_eq!(on_disk().watchlist, ["AAPL", "MSFT", "AMD", "NVDA"]);
    press(&mut app, KeyCode::Char('s'));
    while !matches!(settings_rows()[app.settings.cursor], SettingsRow::Save) {
        press(&mut app, KeyCode::Down);
    }
    press(&mut app, KeyCode::Enter);
    assert!(!app.settings.open, "{:?}", app.settings.message);
    assert_eq!(on_disk().watchlist, ["AAPL", "MSFT", "AMD", "NVDA"]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A session on tickers from the command line keeps them with Save: that is
/// what Save is for there.
#[test]
fn settings_save_keeps_a_command_line_list_on_purpose() {
    let dir = std::env::temp_dir().join(format!("alphai-tui-save-cli-{}", std::process::id()));
    let path = dir.join("config.toml");
    let _ = std::fs::remove_dir_all(&dir);
    let mut app = fake_app();
    app.config_path = Some(path.clone());
    let saved = Config {
        watchlist: vec!["TSLA".into()],
        ..Config::default()
    };
    crate::config::save_to(&path, &saved).unwrap();
    app.config.watchlist = vec!["TSLA".into()];
    app.watchlist_saved = false;
    press(&mut app, KeyCode::Char('s'));
    while !matches!(settings_rows()[app.settings.cursor], SettingsRow::Save) {
        press(&mut app, KeyCode::Down);
    }
    press(&mut app, KeyCode::Enter);
    assert!(!app.settings.open, "{:?}", app.settings.message);
    let on_disk = crate::config::load_from(&path).unwrap().unwrap();
    assert_eq!(on_disk.watchlist, ["AAPL", "MSFT"]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A config with a typo used to load as the defaults, and the next `a`
/// wrote those defaults over it, keys and all. A keypress now leaves such
/// a file alone and says why; Save, which is explicit, keeps a copy of it
/// before writing what is on screen.
#[test]
fn a_config_that_does_not_load_is_not_written_over() {
    let dir = std::env::temp_dir().join(format!("alphai-tui-unread-{}", std::process::id()));
    let path = dir.join("config.toml");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let raw = "every = \"often\"\n\n[keys]\nalphai = \"ak_live_x\"\n";
    std::fs::write(&path, raw).unwrap();
    let mut app = fake_app();
    app.config_path = Some(path.clone());
    app.on_defaults = true;

    press(&mut app, KeyCode::Char('a'));
    for c in "nvda".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.symbols, ["AAPL", "MSFT", "NVDA"]);
    let (notice, _) = app.notice.clone().expect("the reader is told");
    assert!(notice.contains("session only"), "{notice}");
    assert!(notice.contains("config.toml did not load"), "{notice}");

    press(&mut app, KeyCode::Char('p'));
    for c in "10 180".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    press(&mut app, KeyCode::Enter);
    let error = app.prompt.error.clone().expect("the prompt says why");
    assert!(error.contains("did not load"), "{error}");
    assert_eq!(app.positions.len(), 1, "kept for the session");
    press(&mut app, KeyCode::Esc);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);

    press(&mut app, KeyCode::Char('s'));
    while !matches!(settings_rows()[app.settings.cursor], SettingsRow::Save) {
        press(&mut app, KeyCode::Down);
    }
    press(&mut app, KeyCode::Enter);
    assert!(!app.settings.open, "{:?}", app.settings.message);
    let (notice, _) = app.notice.clone().expect("the copy is named");
    assert!(notice.contains("config.toml.broken"), "{notice}");
    assert_eq!(
        std::fs::read_to_string(dir.join("config.toml.broken")).unwrap(),
        raw
    );
    let saved = crate::config::load_from(&path).unwrap().unwrap();
    assert_eq!(saved.watchlist, ["AAPL", "MSFT", "NVDA"]);
    assert!(!app.on_defaults, "the file holds what is on screen now");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A session that started on a file that did not load holds the defaults.
/// Once the file is fixed while the app runs, Save would write those over
/// the fix, keys and the sections the settings screen does not show, so it
/// asks for a restart instead and leaves the file alone. Keypress writes
/// still go in: they change one line of the file as it is.
#[test]
fn save_asks_for_a_restart_once_a_broken_config_is_fixed() {
    let dir = std::env::temp_dir().join(format!("alphai-tui-fixed-{}", std::process::id()));
    let path = dir.join("config.toml");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = fake_app();
    app.config_path = Some(path.clone());
    app.on_defaults = true;

    let fixed = "[keys]\nalphai = \"ak_live_x\"\n\n[theme]\naccent = \"magenta\"\n";
    std::fs::write(&path, fixed).unwrap();
    press(&mut app, KeyCode::Char('s'));
    while !matches!(settings_rows()[app.settings.cursor], SettingsRow::Save) {
        press(&mut app, KeyCode::Down);
    }
    press(&mut app, KeyCode::Enter);
    assert!(app.settings.open, "Save wrote the defaults over the fix");
    let message = app.settings.message.clone().unwrap_or_default();
    assert!(message.contains("restart"), "{message}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), fixed);
    press(&mut app, KeyCode::Esc);

    press(&mut app, KeyCode::Char('a'));
    for c in "nvda".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    press(&mut app, KeyCode::Enter);
    let saved = crate::config::load_from(&path).unwrap().unwrap();
    assert_eq!(
        saved.keys.get("alphai").map(String::as_str),
        Some("ak_live_x")
    );
    assert!(saved.theme.is_some(), "[theme] went missing");
    assert_eq!(saved.watchlist, ["AAPL", "MSFT", "NVDA"]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// An edit that could not reach a broken file is not dropped once the
/// file is fixed: the next keypress write and Save both lay it over the
/// file as it is then.
#[test]
fn edits_that_missed_a_broken_config_land_once_it_is_fixed() {
    let dir = std::env::temp_dir().join(format!("alphai-tui-pending-{}", std::process::id()));
    let path = dir.join("config.toml");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(&path, "every = \"often\"\n").unwrap();
    let mut app = fake_app();
    app.config_path = Some(path.clone());
    let held = |cfg: &Config| -> Vec<String> {
        crate::config::resolve(cfg, None)
            .0
            .positions
            .into_iter()
            .map(|p| p.symbol)
            .collect()
    };
    let type_position = |app: &mut App, line: &str| {
        press(app, KeyCode::Char('p'));
        for _ in 0..app.prompt.input.len() {
            press(app, KeyCode::Backspace);
        }
        for c in line.chars() {
            press(app, KeyCode::Char(c));
        }
        press(app, KeyCode::Enter);
    };

    type_position(&mut app, "10 180");
    assert!(
        app.prompt.error.is_some(),
        "the write to a broken file went through"
    );
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.pending_edits.len(), 1);

    // Fixed by hand, with a holding of its own.
    let mut fixed = Config::default();
    fixed.set_position(&Position {
        symbol: "TSLA".into(),
        qty: 3.0,
        avg_price: 250.0,
    });
    crate::config::save_to(&path, &fixed).unwrap();

    // Save: the holding typed while the file was broken is in it.
    press(&mut app, KeyCode::Char('s'));
    while !matches!(settings_rows()[app.settings.cursor], SettingsRow::Save) {
        press(&mut app, KeyCode::Down);
    }
    press(&mut app, KeyCode::Enter);
    assert!(!app.settings.open, "{:?}", app.settings.message);
    let on_disk = crate::config::load_from(&path).unwrap().unwrap();
    assert_eq!(held(&on_disk), ["TSLA", "AAPL"]);
    assert!(app.pending_edits.is_empty());

    // The same through the next keypress instead of Save.
    std::fs::write(&path, "every = \"often\"\n").unwrap();
    press(&mut app, KeyCode::Down);
    type_position(&mut app, "1 400");
    press(&mut app, KeyCode::Esc);
    crate::config::save_to(&path, &fixed).unwrap();
    press(&mut app, KeyCode::Char('a'));
    for c in "nvda".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    press(&mut app, KeyCode::Enter);
    let on_disk = crate::config::load_from(&path).unwrap().unwrap();
    assert_eq!(held(&on_disk), ["TSLA", "MSFT"]);
    assert_eq!(on_disk.watchlist, ["AAPL", "MSFT", "NVDA"]);
    assert!(app.pending_edits.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The stderr warning about such a file is behind the TUI until it exits,
/// and a session without its keys or watchlist would read as a lost
/// config, so the footer says it at startup.
#[test]
fn a_config_that_did_not_load_is_named_at_startup() {
    let (_tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let (alphai_tx, _alphai_rx) = tokio::sync::mpsc::unbounded_channel();
    let source = make_source("yahoo", &Config::default()).unwrap();
    let app = App::new(AppInit {
        positions: Vec::new(),
        shared_symbols: Arc::new(RwLock::new(vec!["AAPL".into()])),
        symbols: vec!["AAPL".into()],
        sessions: Sessions::Regular,
        source: Arc::new(RwLock::new(source)),
        source_name: "yahoo",
        range: Range::D1,
        interval: Interval::M5,
        params: Arc::new(RwLock::new((Range::D1, Interval::M5, Sessions::Regular))),
        every: Arc::new(RwLock::new(std::time::Duration::from_secs(15))),
        rx,
        refresh: Arc::new(Notify::new()),
        alphai_tx,
        config: Config::default(),
        config_path: Some("/somewhere/alphai-tui/config.toml".into()),
        theme: Theme::default(),
        theme_name: crate::theme::DEFAULT_PRESET,
        chart: ChartDefaults::default(),
        ui: UiDefaults::default(),
        keymap: crate::keymap::Keymap::default(),
        alphai_enabled: false,
        config_error: Some("TOML parse error at line 1, column 9".into()),
        source_fallback: true,
    });
    assert!(!app.settings.open);
    let (notice, _) = app.notice.clone().expect("the footer says it");
    assert!(
        notice.contains("config.toml did not load (TOML parse error at line 1, column 9)"),
        "{notice}"
    );
    assert!(notice.contains("restart"), "{notice}");
    assert!(app.on_defaults);
}

/// `E` on a chart it cannot change says why instead of flipping in silence.
#[test]
fn extended_hours_explain_why_they_cannot_draw() {
    // The chart's label agrees: not "no data", which a poll might fill.
    let mut app = fake_app();
    app.source_extended = false;
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    let screen = render(&mut app);
    assert!(screen.contains("ext n/a"), "screen:\n{screen}");

    let mut app = fake_app();
    let notice = |app: &App| app.notice.as_ref().map(|(n, _)| n.clone());

    // A US listing on an intraday chart: the key just works.
    press(&mut app, KeyCode::Char('E'));
    assert_eq!(notice(&app), None);
    press(&mut app, KeyCode::Char('E'));

    app.interval = Interval::D1;
    press(&mut app, KeyCode::Char('E'));
    assert!(notice(&app).unwrap().contains("Daily candles"));
    // Read in full on a common terminal: it leads the footer, not trails it.
    let screen = render_sized(&mut app, 110, 32);
    let footer = screen.lines().last().unwrap();
    assert!(footer.contains("pick an intraday preset (t)"), "{footer}");
    press(&mut app, KeyCode::Char('E'));
    app.notice = None;

    // Turning it off needs no explanation.
    press(&mut app, KeyCode::Char('E'));
    app.notice = None;
    press(&mut app, KeyCode::Char('E'));
    assert_eq!(notice(&app), None);

    app.interval = Interval::M5;
    app.source_extended = false;
    app.source_name = "finnhub";
    press(&mut app, KeyCode::Char('E'));
    let why = notice(&app).unwrap();
    assert!(why.starts_with("finnhub has no candle history"), "{why}");
    press(&mut app, KeyCode::Char('E'));

    app.source_extended = true;
    app.symbols.push("BTC-USD".into());
    app.selected = 2;
    app.notice = None;
    press(&mut app, KeyCode::Char('E'));
    assert!(notice(&app).unwrap().contains("around the clock"));
    press(&mut app, KeyCode::Char('E'));

    app.symbols.push("VOD.L".into());
    app.selected = 3;
    press(&mut app, KeyCode::Char('E'));
    assert!(
        notice(&app)
            .unwrap()
            .contains("US listings only, not VOD.L")
    );
}

/// `--hide-source`: the provider's name is off the header, the rail and the
/// chart labels in every view; without the flag it shows.
#[test]
fn hide_source_keeps_the_provider_off_screen() {
    let mut app = fake_app();
    app.source_name = "tiingo";
    for data in app.data.values_mut() {
        data.quote.timing.regular_feed = crate::domain::PriceFeed::Tiingo;
        for c in &mut data.candles {
            c.feed = crate::domain::PriceFeed::Tiingo;
        }
    }
    let screen = render_sized(&mut app, 160, 40);
    assert!(screen.contains("tiingo"), "{screen}");
    app.hide_source = true;
    for view in ui::VIEWS {
        app.view_idx = ui::view_index(view.id());
        let screen = render_sized(&mut app, 160, 40);
        assert!(
            !screen.to_lowercase().contains("tiingo"),
            "{:?}:\n{screen}",
            view.id()
        );
    }
}
