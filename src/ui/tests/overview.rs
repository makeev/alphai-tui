//! The Split overview: a line per watched ticker with its news beside its
//! price, what it costs in requests, and the switch to the chart layout.

use std::time::Duration;

use super::*;
use crate::alphai::radar::Snapshot;
use crate::alphai::{RadarRequest, RadarScope, RadarWindow};
use crate::app::SplitLayout;
use crate::theme::{PRESETS, Panels};
use crate::ui::hits::Button;

const BODY: &str = include_str!("../../../tests/fixtures/radar.json");
/// The fixture's tickers, one with no news, and a provider's own symbol.
pub(super) const LIST: [&str; 10] = [
    "TSLA",
    "AAPL",
    "AVGO",
    "COST",
    "BTC-USD",
    "NVDA",
    "AMZN",
    "NEWCO",
    "MSFT",
    "BINANCE:X",
];

pub(super) fn reading() -> Snapshot {
    serde_json::from_str(BODY).unwrap()
}

fn watchlist_request(app: &App) -> RadarRequest {
    RadarRequest {
        scope: RadarScope::Watchlist,
        window: RadarWindow::H24,
        tickers: crate::alphai::radar::askable(&app.symbols),
    }
}

pub(super) fn arrive(app: &mut App, data: Snapshot) {
    let request = watchlist_request(app);
    app.apply_alphai(alphai::Event::Radar {
        request,
        data: Box::new(data),
    });
}

pub(super) fn overview_app(
    symbols: &[&str],
) -> (App, tokio::sync::mpsc::UnboundedReceiver<alphai::Cmd>) {
    let (mut app, cmds) = empty_app_with_cmds(symbols.iter().map(|s| s.to_string()).collect());
    let donor = fake_app();
    for (i, symbol) in symbols.iter().enumerate() {
        let mut data = donor.data["AAPL"].clone();
        data.quote.symbol = symbol.to_string();
        data.quote.price = 100.0 + i as f64;
        app.data.insert(symbol.to_string(), data);
    }
    app.frozen_now = reading().as_of;
    app.split_layout = SplitLayout::Overview;
    cache_empty_calendar(&mut app);
    (app, cmds)
}

pub(super) fn sent(cmds: &mut tokio::sync::mpsc::UnboundedReceiver<alphai::Cmd>) -> (usize, usize) {
    let (mut radar, mut news) = (0, 0);
    while let Ok(cmd) = cmds.try_recv() {
        match cmd {
            alphai::Cmd::FetchRadar(_) => radar += 1,
            alphai::Cmd::FetchNews { .. } => news += 1,
            _ => {}
        }
    }
    (radar, news)
}

fn line<'a>(screen: &'a str, symbol: &str) -> &'a str {
    screen
        .lines()
        .skip_while(|l| !l.contains("Watchlist"))
        .find(|l| {
            l.trim_start_matches(['│', '▶', ' ', '▌', '▐', '▕', '▏'])
                .starts_with(symbol)
        })
        .unwrap_or_else(|| panic!("no line for {symbol}:\n{screen}"))
}

#[test]
fn every_ticker_has_its_price_and_its_news_on_one_line() {
    let (mut app, _cmds) = overview_app(&LIST);
    arrive(&mut app, reading());
    let screen = render_sized(&mut app, 137, 40);
    let tsla = line(&screen, "TSLA");
    assert!(tsla.contains("100.00") && tsla.contains("15 / "), "{tsla}");
    // Past the elevated mark the gauge runs over its fourth cell.
    assert!(tsla.contains("━━━━"), "{tsla}");
    assert!(
        tsla.contains("8-K "),
        "a filing of the day is named: {tsla}"
    );
    assert!(
        line(&screen, "AVGO").contains("insiders bought"),
        "{screen}"
    );
    // Its usual pace: an empty gauge, not a missing one.
    assert!(line(&screen, "NVDA").contains("──────"), "{screen}");
    // Asked about and absent from the answer is no news; a symbol the API
    // cannot spell never was asked about.
    assert!(line(&screen, "MSFT").contains("no news found"), "{screen}");
    assert!(
        line(&screen, "BINANCE:X").contains("prices only"),
        "{screen}"
    );
    // Too little history has no usual count and no gauge.
    let newco = line(&screen, "NEWCO");
    assert!(newco.contains(" / -") && !newco.contains('─'), "{newco}");
    // The plan's delay is on screen with the numbers it applies to.
    assert!(screen.contains("60 min delay on this plan"), "{screen}");
}

/// Before the answer nothing says "none", and a failure says so on the
/// border without taking the prices or the last reading down.
#[test]
fn an_unknown_reading_never_reads_as_no_news() {
    let (mut app, _cmds) = overview_app(&["TSLA", "MSFT"]);
    let screen = render_sized(&mut app, 137, 40);
    assert!(!screen.contains("no news found"), "{screen}");
    let error = || alphai::Event::Error {
        key: App::watchlist_radar_key(),
        error: "API 503".into(),
    };
    app.apply_alphai(error());
    let screen = render_sized(&mut app, 137, 40);
    assert!(screen.contains("radar: API 503 · r retries"), "{screen}");
    assert!(!screen.contains("no news found"), "{screen}");
    assert!(line(&screen, "TSLA").contains("100.00"), "{screen}");

    app.alphai_errors.clear();
    arrive(&mut app, reading());
    app.apply_alphai(error());
    let screen = render_sized(&mut app, 137, 40);
    assert!(line(&screen, "TSLA").contains("15 / "), "{screen}");
    assert!(screen.contains("radar: API 503"), "{screen}");
}

/// One request for the list however long it is, and no second one while it
/// is under way, after it failed, or behind an overlay.
#[test]
fn the_whole_list_costs_one_request() {
    let names: Vec<String> = (0..40).map(|i| format!("T{i}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (mut app, mut cmds) = overview_app(&names);
    app.help.open = true;
    app.ensure_alphai_data();
    assert_eq!(sent(&mut cmds), (0, 0), "fetched under an overlay");
    app.help.open = false;
    app.ensure_alphai_data();
    app.ensure_alphai_data();
    assert_eq!(sent(&mut cmds), (1, 1));
    app.apply_alphai(alphai::Event::Error {
        key: App::watchlist_radar_key(),
        error: "API 429".into(),
    });
    app.ensure_alphai_data();
    assert_eq!(sent(&mut cmds), (0, 0), "retried on its own");
    press(&mut app, KeyCode::Char('r'));
    app.ensure_alphai_data();
    assert_eq!(sent(&mut cmds).0, 1, "r is the retry");
}

/// An hour-late reading is renewed every half hour, a live one with the
/// feeds; `r` for prices does not renew a reading minutes old.
#[test]
fn a_delayed_plan_asks_less_often() {
    for (delay, factor) in [(3600, 6), (900, 1), (0, 1)] {
        let (mut app, mut cmds) = overview_app(&["TSLA"]);
        let mut data = reading();
        data.access.delay_seconds = delay;
        arrive(&mut app, data);
        let ttl = app.alphai_ttl;
        let now = app.now();
        app.ensure_alphai_data_at(now, Instant::now() + ttl * factor - Duration::from_secs(5));
        assert_eq!(sent(&mut cmds).0, 0, "{delay}s: too early");
        press(&mut app, KeyCode::Char('r'));
        app.ensure_alphai_data();
        assert_eq!(sent(&mut cmds).0, 0, "{delay}s: r renewed a fresh reading");
        app.ensure_alphai_data_at(now, Instant::now() + ttl * factor + Duration::from_secs(5));
        assert_eq!(sent(&mut cmds).0, 1, "{delay}s: overdue");
    }
}

#[test]
fn only_a_ticker_it_was_not_asked_about_renews_the_reading_early() {
    let (mut app, mut cmds) = overview_app(&["TSLA", "AAPL", "NVDA"]);
    arrive(&mut app, reading());
    press(&mut app, KeyCode::Char('d'));
    app.ensure_alphai_data();
    assert_eq!(sent(&mut cmds).0, 0, "removing a ticker fetched");
    press(&mut app, KeyCode::Char('a'));
    for c in "COST".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    press(&mut app, KeyCode::Enter);
    app.ensure_alphai_data();
    assert_eq!(sent(&mut cmds).0, 1);
}

/// Walking down the list asks for the feed the cursor stops on, not for
/// the ones it passes.
#[test]
fn feeds_wait_for_the_cursor_to_rest() {
    let (mut app, mut cmds) = overview_app(&LIST);
    arrive(&mut app, reading());
    app.ensure_alphai_data();
    assert_eq!(sent(&mut cmds).1, 1, "the first ticker's feed");
    for _ in 0..5 {
        press(&mut app, KeyCode::Down);
        app.ensure_alphai_data();
    }
    assert_eq!(sent(&mut cmds).1, 0, "fetched a feed in passing");
    let now = app.now();
    app.ensure_alphai_data_at(now, Instant::now() + Duration::from_secs(1));
    match cmds.try_recv() {
        Ok(alphai::Cmd::FetchNews { symbol, .. }) => assert_eq!(symbol.as_deref(), Some("NVDA")),
        _ => panic!("the ticker the cursor rests on has no feed"),
    }
    // The chart layout keeps its behaviour: no waiting, and no reading.
    press(&mut app, KeyCode::Char('x'));
    assert_eq!(app.split_layout, SplitLayout::Chart);
    app.radar.clear();
    press(&mut app, KeyCode::Down);
    app.ensure_alphai_data();
    assert_eq!(sent(&mut cmds), (0, 1));
}

/// A key change drops the reading with everything else the old plan got.
#[test]
fn a_new_key_starts_without_the_old_reading() {
    let (mut app, _cmds) = overview_app(&["TSLA"]);
    arrive(&mut app, reading());
    app.change_alphai_key(Some("k".into()));
    assert!(app.radar.is_empty());
}

#[test]
fn without_a_key_the_list_is_the_price_table_and_nothing_is_asked() {
    let (mut app, mut cmds) = overview_app(&["TSLA", "AAPL", "NVDA"]);
    app.alphai_enabled = false;
    app.ensure_alphai_data();
    assert!(cmds.try_recv().is_err());
    let screen = render_sized(&mut app, 137, 37);
    assert!(
        screen.contains("Lo–Hi") && !screen.contains("News/usual"),
        "{screen}"
    );
    assert!(screen.contains("Connect AlphAI"), "{screen}");
}

#[test]
fn x_and_the_pills_switch_the_layout_and_the_config_starts_it() {
    let (mut app, _cmds) = overview_app(&["TSLA", "AAPL"]);
    assert_eq!(app.split_layout, SplitLayout::Overview);
    let screen = render_sized(&mut app, 137, 37);
    assert!(screen.contains(" x  desk overview chart "), "{screen}");
    assert!(
        app.hits
            .buttons
            .iter()
            .any(|(_, b)| *b == Button::SplitLayout(SplitLayout::Chart))
    );
    press(&mut app, KeyCode::Char('x'));
    let screen = render_sized(&mut app, 137, 37);
    assert!(!screen.contains("News/usual"), "{screen}");
    press(&mut app, KeyCode::Char('x'));
    assert_eq!(app.split_layout, SplitLayout::Desk);
    press(&mut app, KeyCode::Char('x'));
    assert_eq!(app.split_layout, SplitLayout::Overview);

    let resolve = |raw: &str| {
        let cfg: Config = toml::from_str(raw).unwrap();
        crate::config::resolve(&cfg, None)
    };
    let (resolved, warnings) = resolve("[ui]\nsplit_layout = \"Chart\"");
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(resolved.ui.split_layout, SplitLayout::Chart);
    let (resolved, warnings) = resolve("[ui]\nsplit_layout = \"grid\"");
    assert_eq!(resolved.ui.split_layout, SplitLayout::Desk);
    assert!(warnings.iter().any(|w| w.contains("split_layout")));
}

/// Eleven tickers are all on screen on the smallest terminal the README
/// names, and a list that does not fit says how much of it is.
#[test]
fn the_list_comes_first_when_rows_are_short() {
    let (mut app, _cmds) = overview_app(&LIST);
    arrive(&mut app, reading());
    let screen = render_sized(&mut app, 80, 24);
    for symbol in LIST {
        assert!(line(&screen, symbol).contains('.'), "{symbol}\n{screen}");
    }
    let names: Vec<String> = (0..40).map(|i| format!("T{i}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (mut app, _cmds) = overview_app(&names);
    app.selected = 39;
    let screen = render_sized(&mut app, 137, 37);
    assert!(screen.contains(" of 40 on screen"), "{screen}");
    assert!(line(&screen, "T39").contains("139.00"), "{screen}");
    assert!(screen.contains("Last bar"), "the chart gave way:\n{screen}");
}

/// Every size from a sliver up, in every palette and frame, and no column
/// cut in half: a price or a count that lost digits would be a wrong one.
#[test]
fn it_draws_at_any_size_without_cutting_a_number() {
    let (mut app, _cmds) = overview_app(&LIST);
    arrive(&mut app, reading());
    app.positions = vec![crate::portfolio::Position {
        symbol: "TSLA".into(),
        qty: 1000.0,
        avg_price: 50.0,
    }];
    for w in [1, 20, 60, 79, 80, 90, 100, 110, 120, 137, 160, 200] {
        for h in [1, 8, 12, 16, 24, 32, 37, 45, 60] {
            let screen = render_sized(&mut app, w, h);
            if w >= 80 && h >= 24 {
                assert!(line(&screen, "TSLA").contains("15 / "), "{w}x{h}\n{screen}");
                assert!(
                    line(&screen, "TSLA").contains("100.00"),
                    "{w}x{h}\n{screen}"
                );
            }
        }
    }
    for (preset, _) in PRESETS {
        for panels in [
            Panels::Lines(ratatui::widgets::BorderType::Rounded),
            Panels::Surface,
        ] {
            app.set_theme(preset);
            app.theme.panels = panels;
            render_sized(&mut app, 137, 37);
        }
    }
}

/// The API takes a hundred tickers at once. The rest keep their prices, and
/// neither look as if they were loading nor get asked about again and again.
#[test]
fn a_watchlist_past_the_limit_is_asked_about_once() {
    let names: Vec<String> = (0..120).map(|i| format!("T{i}")).collect();
    let symbols: Vec<&str> = names.iter().map(String::as_str).collect();
    let (mut app, mut cmds) = overview_app(&symbols);
    app.ensure_alphai_data();
    assert_eq!(sent(&mut cmds).0, 1);
    arrive(&mut app, reading());
    app.ensure_alphai_data();
    assert_eq!(sent(&mut cmds).0, 0);
    let screen = render_sized(&mut app, 137, 160);
    assert!(line(&screen, "T99").contains("no news found"), "{screen}");
    assert!(line(&screen, "T100").contains("prices only"), "{screen}");
    assert!(!screen.contains("  … "), "{screen}");
}

/// A ticker added after the reading, whose own request then failed, is
/// unknown. It is neither quiet nor outside what the API covers.
#[test]
fn a_failed_renewal_does_not_write_a_new_ticker_off() {
    let (mut app, _cmds) = overview_app(&["TSLA", "AAPL", "BINANCE:X"]);
    arrive(&mut app, reading());
    app.symbols.push("MSFT".into());
    app.apply_alphai(alphai::Event::Error {
        key: "radar:watchlist:24h".into(),
        error: "API 503".into(),
    });
    let screen = render_sized(&mut app, 137, 37);
    let row = line(&screen, "MSFT");
    assert!(!row.contains("prices only"), "{screen}");
    assert!(!row.contains("no news"), "{screen}");
    assert!(line(&screen, "TSLA").contains("15 / 2.4"), "{screen}");
    assert!(
        line(&screen, "BINANCE:X").contains("prices only"),
        "{screen}"
    );
}

/// Feeds already cached wait for the cursor too: a filter change or an
/// expired one would otherwise cost a request per row walked past.
#[test]
fn cached_feeds_wait_for_the_cursor_as_well() {
    let list = ["TSLA", "AAPL", "AVGO", "COST"];
    let (mut app, mut cmds) = overview_app(&list);
    arrive(&mut app, reading());
    for symbol in list {
        head_fetch(&mut app, symbol, Vec::new(), Some(5));
    }
    app.ensure_alphai_data();
    sent(&mut cmds);
    press(&mut app, KeyCode::Char('+'));
    for _ in 0..3 {
        press(&mut app, KeyCode::Down);
        app.ensure_alphai_data();
    }
    assert_eq!(
        sent(&mut cmds),
        (0, 0),
        "a row passed is a row not paid for"
    );
    let later = std::time::Instant::now() + Duration::from_secs(2);
    app.ensure_alphai_data_at(app.now(), later);
    assert_eq!(sent(&mut cmds), (0, 1));
}

/// A feed nobody can see is not fetched; a narrow tall screen shows both.
#[test]
fn the_feed_is_fetched_only_where_it_is_drawn() {
    let names: Vec<String> = (0..20).map(|i| format!("T{i}")).collect();
    let symbols: Vec<&str> = names.iter().map(String::as_str).collect();
    let (mut app, mut cmds) = overview_app(&symbols);
    let screen = render_sized(&mut app, 80, 24);
    assert!(!screen.contains("╭ News"), "{screen}");
    app.ensure_alphai_data();
    assert_eq!(sent(&mut cmds), (1, 0));
    let screen = render_sized(&mut app, 95, 45);
    assert!(
        screen.contains("Last bar") && screen.contains(" News "),
        "{screen}"
    );
    app.ensure_alphai_data();
    assert_eq!(sent(&mut cmds), (0, 1));
}

/// Past a hundred tickers a removal lets the next one in; that alone is no
/// reason to ask again.
#[test]
fn removing_from_a_very_long_list_costs_nothing() {
    let names: Vec<String> = (0..120).map(|i| format!("T{i}")).collect();
    let symbols: Vec<&str> = names.iter().map(String::as_str).collect();
    let (mut app, mut cmds) = overview_app(&symbols);
    app.ensure_alphai_data();
    arrive(&mut app, reading());
    sent(&mut cmds);
    for _ in 0..3 {
        press(&mut app, KeyCode::Char('d'));
        app.ensure_alphai_data();
    }
    assert_eq!(app.symbols.len(), 117);
    assert_eq!(sent(&mut cmds).0, 0);
}

/// `BRK.B` is answered as `BRK-B`: the row keeps the reader's spelling.
#[test]
fn a_share_class_keeps_the_readers_spelling() {
    let (mut app, _cmds) = overview_app(&["TSLA", "BRK.B"]);
    let mut data = reading();
    data.results[1].ticker = "BRK-B".into();
    let headline = data.results[1].lead().unwrap().title.clone();
    arrive(&mut app, data);
    let screen = render_sized(&mut app, 160, 45);
    assert!(line(&screen, "BRK.B").contains(&headline), "{screen}");
}

/// A failed renewal keeps the rows, so it keeps their time as well.
#[test]
fn an_error_does_not_hide_how_old_the_reading_is() {
    let (mut app, _cmds) = overview_app(&["TSLA", "AAPL"]);
    arrive(&mut app, reading());
    app.apply_alphai(alphai::Event::Error {
        key: "radar:watchlist:24h".into(),
        error: "API 503".into(),
    });
    for width in [80, 137] {
        let screen = render_sized(&mut app, width, 30);
        let row = screen.lines().find(|l| l.contains("API 503")).unwrap();
        assert!(
            row.contains("as of") && row.contains("60 min delay"),
            "{screen}"
        );
    }
}
