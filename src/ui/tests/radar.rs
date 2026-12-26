//! The Radar view: its scopes and windows, the cursor that follows a
//! ticker through a new reading, and where a row leads.

use super::*;
use crate::alphai::radar::Snapshot;
use crate::alphai::{RadarRequest, RadarScope, RadarWindow};
use crate::app::PromptKind;
use crate::ui::ViewId;
use crate::ui::hits::{Button, ListKind};
use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

const BODY: &str = include_str!("../../../tests/fixtures/radar.json");

fn reading() -> Snapshot {
    serde_json::from_str(BODY).unwrap()
}

fn arrive(app: &mut App, scope: RadarScope, data: Snapshot) {
    let tickers = match scope {
        RadarScope::Market => Vec::new(),
        RadarScope::Watchlist => app.symbols.clone(),
    };
    app.apply_alphai(alphai::Event::Radar {
        request: RadarRequest {
            scope,
            window: RadarWindow::H24,
            tickers,
        },
        data: Box::new(data),
    });
}

/// AAPL and MSFT watched, the fixture as the market's reading.
fn radar_app() -> (App, tokio::sync::mpsc::UnboundedReceiver<alphai::Cmd>) {
    let (mut app, cmds) = empty_app_with_cmds(vec!["AAPL".into(), "MSFT".into()]);
    app.data = fake_app().data;
    app.frozen_now = reading().as_of;
    cache_empty_calendar(&mut app);
    press(&mut app, KeyCode::Char('0'));
    assert_eq!(app.view_id(), ViewId::Radar);
    arrive(&mut app, RadarScope::Market, reading());
    (app, cmds)
}

fn mouse(app: &mut App, kind: MouseEventKind, column: u16, row: u16) -> bool {
    app.handle_mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })
}

#[test]
fn the_list_and_its_pane_say_what_the_reading_says() {
    let (mut app, _cmds) = radar_app();
    app.radar_ticker = Some("TSLA".into());
    let screen = render_sized(&mut app, 137, 37);
    assert!(
        screen.contains("412 tickers with news · 2 elevated"),
        "{screen}"
    );
    assert!(screen.contains("60 min delay on this plan"), "{screen}");
    assert!(
        screen.contains("15 stories in 24h, usually 2.4 · elevated · 11 outlets"),
        "{screen}"
    );
    assert!(
        screen.contains("tone · mixed -0.03, down 0.05 from the 24h before"),
        "{screen}"
    );
    assert!(screen.contains("25 Dec 8-K"), "{screen}");
    // Names as people write them, not as EDGAR stores them.
    assert!(screen.contains("Costco Wholesale Corp "), "{screen}");
    // The watched one is marked among the market's.
    assert!(
        screen.contains("AAPL •") && !screen.contains("TSLA •"),
        "{screen}"
    );

    app.radar_ticker = Some("AVGO".into());
    let screen = render_sized(&mut app, 137, 37);
    assert!(screen.contains("3 insiders bought, 1d ago"), "{screen}");
    app.radar_ticker = Some("BTC-USD".into());
    let screen = render_sized(&mut app, 137, 37);
    assert!(screen.contains("Not an SEC filer"), "{screen}");
    assert!(screen.contains("no more than usual"), "{screen}");
    app.radar_ticker = Some("NEWCO".into());
    let screen = render_sized(&mut app, 137, 37);
    assert!(screen.contains("too little history to compare"), "{screen}");
    assert!(screen.contains("too few stories to say"), "{screen}");
}

/// The reading describes coverage. The site and the API hold the same
/// line: it is not a trading signal and nothing in it is confirmed.
#[test]
fn nothing_on_screen_sells_it_as_a_signal() {
    let (mut app, _cmds) = radar_app();
    for view in [ViewId::Radar, ViewId::Split] {
        app.view_idx = ui::view_index(view);
        arrive(&mut app, RadarScope::Watchlist, reading());
        let screen = render_sized(&mut app, 200, 60).to_lowercase();
        for word in ["signal", "confirmed", "bullish", "opportunit", "spike"] {
            assert!(!screen.contains(word), "{word} in {view:?}:\n{screen}");
        }
    }
}

/// Four readings, each fetched once and only when looked at.
#[test]
fn scope_and_window_keep_a_reading_each() {
    let (mut app, mut cmds) = radar_app();
    let mut asked = |app: &mut App| {
        app.ensure_alphai_data();
        let mut keys = Vec::new();
        while let Ok(cmd) = cmds.try_recv() {
            match cmd {
                alphai::Cmd::FetchRadar(r) => {
                    let named = !r.tickers.is_empty();
                    assert_eq!(named, r.scope == RadarScope::Watchlist);
                    keys.push(r.key());
                }
                alphai::Cmd::FetchNews { .. } => panic!("the Radar view shows no feed"),
                _ => {}
            }
        }
        keys
    };
    assert!(asked(&mut app).is_empty(), "the market is loaded");
    press(&mut app, KeyCode::Char('t'));
    assert_eq!(asked(&mut app), ["radar:market:4h"]);
    press(&mut app, KeyCode::Char('f'));
    assert_eq!(asked(&mut app), ["radar:watchlist:4h"]);
    press(&mut app, KeyCode::Char('T'));
    assert_eq!(asked(&mut app), ["radar:watchlist:24h"]);
    press(&mut app, KeyCode::Char('f'));
    assert!(asked(&mut app).is_empty(), "the first one is still fresh");
    // r renews the one on screen and keeps it there meanwhile.
    press(&mut app, KeyCode::Char('r'));
    assert_eq!(asked(&mut app), ["radar:market:24h"]);
    assert!(render_sized(&mut app, 137, 37).contains("Tesla"));
    press(&mut app, KeyCode::Char('r'));
    assert!(
        asked(&mut app).is_empty(),
        "asked again while one is in flight"
    );
}

#[test]
fn the_cursor_stays_on_its_ticker_through_a_new_reading() {
    let (mut app, _cmds) = radar_app();
    // It opens on the ticker selected elsewhere.
    assert_eq!(app.focused_symbol(), "AAPL");
    press(&mut app, KeyCode::Down);
    assert_eq!(app.focused_symbol(), "AVGO");
    let mut data = reading();
    data.results.reverse();
    arrive(&mut app, RadarScope::Market, data);
    assert_eq!(app.focused_symbol(), "AVGO");
    press(&mut app, KeyCode::PageDown);
    let last = reading().results[0].ticker.clone();
    assert_eq!(app.focused_symbol(), last);
    press(&mut app, KeyCode::PageUp);
    assert_eq!(app.radar_row(), Some(0));
    // Gone from the reading, it falls back rather than pointing nowhere.
    app.radar_ticker = Some("GONE".into());
    assert_eq!(app.focused_symbol(), "AAPL");
    arrive(&mut app, RadarScope::Market, Snapshot::default());
    assert_eq!(app.radar_row(), None);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.view_id(), ViewId::Radar);
    assert!(render_sized(&mut app, 137, 37).contains("no ticker had news"));
}

/// Enter opens the row's own feed, watched or not. Views that need a price
/// go back to the watchlist, since nobody polls one for it.
#[test]
fn a_row_leads_to_its_news_and_never_to_a_chart_that_cannot_load() {
    let (mut app, mut cmds) = radar_app();
    app.radar_ticker = Some("TSLA".into());
    let screen = render_sized(&mut app, 137, 37);
    assert!(screen.contains("TSLA not on the watchlist"), "{screen}");
    app.news_scope = crate::app::NewsScope::Market;
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.view_id(), ViewId::News);
    app.ensure_alphai_data();
    let feed = std::iter::from_fn(|| cmds.try_recv().ok()).find_map(|cmd| match cmd {
        alphai::Cmd::FetchNews { symbol, .. } => Some(symbol),
        _ => None,
    });
    assert_eq!(feed, Some(Some("TSLA".into())));
    // The insider and earnings views follow it too.
    press(&mut app, KeyCode::Char('5'));
    assert_eq!(app.selected_symbol(), "TSLA");
    for view in ['4', '1', '3'] {
        app.view_idx = ui::view_index(ViewId::Radar);
        app.radar_ticker = Some("TSLA".into());
        press(&mut app, KeyCode::Char('2'));
        assert_eq!(app.selected_symbol(), "TSLA");
        press(&mut app, KeyCode::Char(view));
        assert_eq!(app.selected_symbol(), "AAPL", "view {view}");
    }
    // A watched one is simply selected.
    app.view_idx = ui::view_index(ViewId::Radar);
    app.radar_ticker = Some("AAPL".into());
    press(&mut app, KeyCode::Char('4'));
    assert_eq!(app.selected_symbol(), "AAPL");
    assert!(app.watchlist_cursor().is_some());
}

#[test]
fn a_offers_the_row_that_is_not_watched_yet() {
    let (mut app, _cmds) = radar_app();
    app.radar_ticker = Some("TSLA".into());
    press(&mut app, KeyCode::Char('a'));
    assert!(app.prompt.open && app.prompt.kind == PromptKind::Ticker);
    assert_eq!(app.prompt.input, "TSLA");
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.symbols, ["AAPL", "MSFT", "TSLA"]);
    press(&mut app, KeyCode::Char('a'));
    assert_eq!(app.prompt.input, "", "a watched row is no suggestion");
}

#[test]
fn the_mouse_picks_rows_and_pills() {
    let (mut app, mut cmds) = radar_app();
    render_sized(&mut app, 137, 37);
    let list = app
        .hits
        .lists
        .iter()
        .find(|l| l.kind == ListKind::Radar)
        .unwrap()
        .area;
    let click = MouseEventKind::Down(MouseButton::Left);
    assert!(mouse(&mut app, click, list.x + 3, list.y));
    assert_eq!(app.focused_symbol(), "TSLA");
    assert!(!mouse(&mut app, click, list.x + 3, list.y), "already there");
    assert!(mouse(
        &mut app,
        MouseEventKind::ScrollDown,
        list.x + 3,
        list.y
    ));
    assert_eq!(app.radar_row(), Some(1));
    assert!(
        !mouse(&mut app, click, list.x + 3, list.bottom() - 1),
        "a blank row"
    );
    let pill = |app: &App, want: Button| {
        app.hits
            .buttons
            .iter()
            .find(|(_, b)| *b == want)
            .map(|(r, _)| *r)
            .unwrap_or_else(|| panic!("no {want:?}"))
    };
    let r = pill(&app, Button::RadarScope(RadarScope::Watchlist));
    assert!(mouse(&mut app, click, r.x + 1, r.y));
    assert_eq!(app.radar_scope, RadarScope::Watchlist);
    render_sized(&mut app, 137, 37);
    let r = pill(&app, Button::RadarWindow(RadarWindow::H4));
    assert!(mouse(&mut app, click, r.x + 1, r.y));
    assert_eq!(app.radar_window, RadarWindow::H4);
    // Pointing costs nothing by itself.
    assert!(cmds.try_recv().is_err());
}

/// The watchlist scope names who had nothing, so no ticker goes missing.
#[test]
fn quiet_tickers_are_named() {
    let (mut app, _cmds) = radar_app();
    press(&mut app, KeyCode::Char('f'));
    arrive(&mut app, RadarScope::Watchlist, reading());
    let screen = render_sized(&mut app, 137, 37);
    assert!(screen.contains("no news found: MSFT"), "{screen}");
    assert!(
        screen.contains("+7.25%"),
        "a watched ticker has its move:\n{screen}"
    );
}

/// 0 was free for a config to use before this view had it.
#[test]
fn a_binding_on_0_wins_over_the_view() {
    let (mut app, _cmds) = empty_app_with_cmds(vec!["AAPL".into()]);
    let mut warnings = Vec::new();
    app.keymap = crate::keymap::Keymap::from_config([("help", vec!["0"])], &mut warnings);
    assert!(warnings.is_empty(), "{warnings:?}");
    press(&mut app, KeyCode::Char('0'));
    assert!(app.help.open);
    assert_eq!(app.view_id(), ViewId::Split);
}

#[test]
fn it_draws_at_any_size_loading_failed_and_loaded() {
    for state in 0..3 {
        let (mut app, _cmds) = radar_app();
        app.radar_ticker = Some("AVGO".into());
        if state < 2 {
            app.radar.clear();
        }
        if state == 1 {
            app.apply_alphai(alphai::Event::Error {
                key: "radar:market:24h".into(),
                error: "API 503".into(),
            });
            let screen = render_sized(&mut app, 80, 24);
            assert!(
                screen.contains("API 503") && screen.contains("press r"),
                "{screen}"
            );
        }
        for w in [1, 20, 60, 80, 99, 100, 110, 137, 160, 200] {
            for h in [1, 8, 12, 16, 24, 32, 37, 60] {
                let screen = render_sized(&mut app, w, h);
                if state == 2 && w >= 80 && h >= 24 {
                    assert!(screen.contains("12 / 5.8"), "{w}x{h}\n{screen}");
                    assert!(screen.contains("3 insiders bought"), "{w}x{h}\n{screen}");
                }
            }
        }
    }
}

#[test]
fn a_rare_ticker_is_not_said_to_have_never_had_news() {
    use crate::ui::radar::usual;
    let said = [26.2, 5.84, 0.05, 0.04, 0.0].map(usual);
    assert_eq!(said, ["26", "5.8", "0.1", "<0.1", "0.0"]);
}

/// Passing through on Tab is no choice: only a row someone picked changes
/// the ticker elsewhere, and only once.
#[test]
fn the_selection_changes_only_when_a_row_was_picked() {
    let (mut app, _cmds) = radar_app();
    // MSFT is not in the reading, so the cursor rests on the first row.
    app.view_idx = ui::view_index(ViewId::Table);
    press(&mut app, KeyCode::Down);
    assert_eq!(app.selected_symbol(), "MSFT");
    press(&mut app, KeyCode::Char('0'));
    assert_eq!(app.radar_row(), Some(0));
    press(&mut app, KeyCode::Char('2'));
    assert_eq!(app.selected_symbol(), "MSFT");
    // Picked once, then another ticker is selected elsewhere.
    press(&mut app, KeyCode::Char('0'));
    press(&mut app, KeyCode::Down);
    let picked = app.focused_symbol();
    press(&mut app, KeyCode::Char('5'));
    assert_eq!(app.selected_symbol(), picked);
    press(&mut app, KeyCode::Char('3'));
    press(&mut app, KeyCode::Down);
    let chosen = app.selected_symbol().to_string();
    press(&mut app, KeyCode::Char('0'));
    press(&mut app, KeyCode::Char('5'));
    assert_eq!(app.selected_symbol(), chosen);
}

#[test]
fn finding_a_ticker_moves_the_cursor_to_its_row() {
    let (mut app, _cmds) = radar_app();
    app.radar_ticker = Some("TSLA".into());
    let find = |app: &mut App, name: &str| {
        press(app, KeyCode::Char('/'));
        for c in name.chars() {
            press(app, KeyCode::Char(c));
        }
        press(app, KeyCode::Enter);
    };
    find(&mut app, "AAPL");
    assert_eq!(app.view_id(), ViewId::Radar);
    assert_eq!(app.focused_symbol(), "AAPL");
    // Watched, but not in the reading: its chart, as from the portfolio.
    find(&mut app, "MSFT");
    assert_eq!(app.view_id(), ViewId::Chart);
    assert_eq!(app.selected_symbol(), "MSFT");
}

#[test]
fn a_removed_ticker_leaves_the_watchlist_reading() {
    let (mut app, mut cmds) = radar_app();
    press(&mut app, KeyCode::Char('f'));
    let mut data = reading();
    data.results.retain(|r| r.ticker == "AAPL");
    arrive(&mut app, RadarScope::Watchlist, data);
    assert!(render_sized(&mut app, 137, 37).contains("1 of 2 with news"));
    press(&mut app, KeyCode::Char('d'));
    assert_eq!(app.symbols, ["MSFT"]);
    let screen = render_sized(&mut app, 137, 37);
    assert!(!screen.contains("Apple"), "{screen}");
    app.ensure_alphai_data();
    assert!(
        !std::iter::from_fn(|| cmds.try_recv().ok())
            .any(|cmd| matches!(cmd, alphai::Cmd::FetchRadar(_)))
    );
}

#[test]
fn typing_over_the_offered_ticker_replaces_it() {
    let (mut app, _cmds) = radar_app();
    app.radar_ticker = Some("TSLA".into());
    press(&mut app, KeyCode::Char('a'));
    for c in "NVDA".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    assert_eq!(app.prompt.input, "NVDA");
    press(&mut app, KeyCode::Esc);
    // Backspace edits the offer instead.
    press(&mut app, KeyCode::Char('a'));
    press(&mut app, KeyCode::Backspace);
    press(&mut app, KeyCode::Char('X'));
    assert_eq!(app.prompt.input, "TSLX");
}

/// The chart beside the news needs a price nobody polls for this ticker.
#[test]
fn news_of_an_unwatched_ticker_promises_no_chart() {
    let (mut app, _cmds) = radar_app();
    head_fetch(
        &mut app,
        "TSLA",
        vec![article("One", "TSLA", 7, "Positive")],
        Some(5),
    );
    app.radar_ticker = Some("TSLA".into());
    press(&mut app, KeyCode::Enter);
    let screen = render_sized(&mut app, 160, 45);
    assert!(screen.contains("One"), "{screen}");
    assert!(!screen.contains("loading"), "{screen}");
}

#[test]
fn a_list_the_api_cannot_be_asked_about_says_so() {
    let (mut app, mut cmds) = empty_app_with_cmds(vec!["BINANCE:X".into()]);
    cache_empty_calendar(&mut app);
    press(&mut app, KeyCode::Char('0'));
    press(&mut app, KeyCode::Char('f'));
    app.ensure_alphai_data();
    assert!(
        !std::iter::from_fn(|| cmds.try_recv().ok())
            .any(|cmd| matches!(cmd, alphai::Cmd::FetchRadar(_)))
    );
    let screen = render_sized(&mut app, 137, 37);
    assert!(screen.contains("prices only"), "{screen}");
    assert!(!screen.contains("loading"), "{screen}");
}

/// Only the API's own word makes a ticker "not a filer".
#[test]
fn missing_filings_are_unknown_unless_the_api_says_why() {
    let (mut app, _cmds) = radar_app();
    let mut data = reading();
    let btc = data
        .results
        .iter()
        .position(|r| r.ticker == "BTC-USD")
        .unwrap();
    data.results[btc].event_context.reason = Some("missing_cik".into());
    arrive(&mut app, RadarScope::Market, data);
    app.radar_ticker = Some("BTC-USD".into());
    let screen = render_sized(&mut app, 137, 37);
    assert!(screen.contains("not known for this ticker"), "{screen}");
}
