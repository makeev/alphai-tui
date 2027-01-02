use super::*;
use crate::alphai::brief::{self, EarningsDate, Event, Snapshot};
use crate::app::PromptKind;
use crate::keymap::Action;
use crate::portfolio::Position;
use crate::ui::hits::{Button, ListKind};
use chrono::DateTime;
use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

fn setup() -> (App, tokio::sync::mpsc::UnboundedReceiver<alphai::Cmd>) {
    let (mut app, rx) = empty_app_with_cmds(vec!["AAPL".into(), "MSFT".into()]);
    app.data = fake_app().data;
    app.frozen_now = DateTime::from_timestamp(1_700_010_000, 0);
    cache_empty_calendar(&mut app);
    press(&mut app, KeyCode::Char('7'));
    (app, rx)
}

fn snapshot() -> Snapshot {
    let story = |ticker: &str, title: &str| Event {
        uid: title.replace(' ', "-"),
        title: title.into(),
        summary: "First results beat expectations.".into(),
        time_published: DateTime::from_timestamp(1_700_004_200, 0).unwrap(),
        matched_tickers: vec![ticker.into()],
        url: "https://example.test/filing".into(),
        source_domain: "example.test".into(),
        relevance_score: 9,
        ..Default::default()
    };
    Snapshot {
        generated_at: DateTime::from_timestamp(1_700_009_000, 0).unwrap(),
        tickers: vec!["AAPL".into(), "MSFT".into()],
        events: vec![story("MSFT", "Cloud growth"), story("AAPL", "New phone")],
        filings: vec![Event {
            source_type: "sec_form4".into(),
            ..story("MSFT", "Director buys")
        }],
        upcoming_earnings: vec![EarningsDate {
            ticker: "AAPL".into(),
            report_date: "2023-12-01".parse().unwrap(),
        }],
        ..Default::default()
    }
}

fn arrive(app: &mut App, result: Result<Snapshot, String>) {
    app.apply_alphai(alphai::Event::Brief {
        tickers: brief::askable(&app.symbols),
        result: result.map(Box::new),
    });
}

fn click(app: &mut App, x: u16, y: u16, kind: MouseEventKind) {
    assert!(app.handle_mouse(MouseEvent {
        kind,
        column: x,
        row: y,
        modifiers: KeyModifiers::NONE,
    }));
}

#[test]
fn saved_brief_starts_on_summary_and_reuses_the_snapshot_across_visits() {
    for (tab, starts_open) in [("summary", true), ("table", false)] {
        let config: Config = toml::from_str(&format!(
            "[ui]\ndefault_view = '{tab}'\nsummary_layout = 'Brief'"
        ))
        .unwrap();
        let (resolved, warnings) = crate::config::resolve(&config, None);
        assert!(warnings.is_empty(), "{warnings:?}");
        let (mut app, mut cmds) = app_with_ui(vec!["AAPL".into(), "MSFT".into()], resolved.ui);
        cache_empty_calendar(&mut app);
        assert_eq!(app.in_brief(), starts_open);
        if !starts_open {
            app.ensure_alphai_data();
            assert!(cmds.try_recv().is_err());
            press(&mut app, KeyCode::Char('7'));
        }
        assert!(app.in_brief());
        app.ensure_alphai_data();
        assert!(matches!(cmds.try_recv(), Ok(alphai::Cmd::FetchBrief(_))));
        arrive(&mut app, Ok(snapshot()));
        press(&mut app, KeyCode::Esc);
        assert!(!app.in_brief());
        press(&mut app, KeyCode::Char('3'));
        press(&mut app, KeyCode::Char('7'));
        assert!(app.in_brief());
        app.ensure_alphai_data();
        assert!(cmds.try_recv().is_err());
    }
}

#[test]
fn auto_decides_once_per_visit_and_never_opens_on_resize() {
    let (mut app, mut cmds) = setup();
    for (width, height) in [(159, 45), (160, 27)] {
        let _ = render_sized(&mut app, width, height);
        assert!(!app.in_brief());
        app.ensure_alphai_data();
        assert!(cmds.try_recv().is_err());
    }
    press(&mut app, KeyCode::Char('3'));
    press(&mut app, KeyCode::Char('7'));
    let _ = render_sized(&mut app, 160, 27);
    assert!(app.in_brief());
    app.ensure_alphai_data();
    assert!(matches!(cmds.try_recv(), Ok(alphai::Cmd::FetchBrief(_))));
    arrive(&mut app, Ok(snapshot()));
    press(&mut app, KeyCode::Esc);
    for (width, height) in [(190, 50), (100, 25), (266, 60)] {
        let _ = render_sized(&mut app, width, height);
        assert!(!app.in_brief());
        app.ensure_alphai_data();
        assert!(cmds.try_recv().is_err());
    }
}

#[test]
fn auto_visits_follow_only_an_event_chosen_on_this_visit() {
    let (mut app, _) = setup();
    let _ = render_sized(&mut app, 160, 27);
    arrive(&mut app, Ok(snapshot()));
    assert_eq!(app.focused_symbol(), "MSFT");
    press(&mut app, KeyCode::Char('2'));
    assert_eq!(app.selected_symbol(), "AAPL");
    press(&mut app, KeyCode::Char('7'));
    let _ = render_sized(&mut app, 160, 27);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Char('4'));
    assert_eq!(app.selected_symbol(), "MSFT");
    press(&mut app, KeyCode::Char('3'));
    press(&mut app, KeyCode::Up);
    assert_eq!(app.selected_symbol(), "AAPL");
    press(&mut app, KeyCode::Char('7'));
    let _ = render_sized(&mut app, 160, 27);
    assert_eq!(app.focused_symbol(), "MSFT");
    press(&mut app, KeyCode::Char('1'));
    assert_eq!(app.selected_symbol(), "AAPL");
    press(&mut app, KeyCode::Char('7'));
    let _ = render_sized(&mut app, 160, 27);
    let (card, _) = app.hits.cards[1];
    click(
        &mut app,
        card.x,
        card.y,
        MouseEventKind::Down(MouseButton::Left),
    );
    press(&mut app, KeyCode::Char('4'));
    assert_eq!(app.selected_symbol(), "MSFT");
}

#[test]
fn tabbing_through_summary_spends_no_brief_request() {
    for (from, key) in [('6', KeyCode::Tab), ('8', KeyCode::BackTab)] {
        let (mut app, mut cmds) = setup();
        let now = Instant::now();
        let later = now + std::time::Duration::from_secs(2);
        for stay in [false, true] {
            press(&mut app, KeyCode::Char(from));
            press(&mut app, key);
            let _ = render_sized(&mut app, 160, 27);
            assert!(app.in_brief());
            app.ensure_alphai_data_at(app.now(), now);
            assert!(cmds.try_recv().is_err());
            if !stay {
                press(&mut app, KeyCode::Char('3'));
            }
            app.ensure_alphai_data_at(app.now(), later);
            if stay {
                assert!(matches!(cmds.try_recv(), Ok(alphai::Cmd::FetchBrief(_))));
            }
            assert!(cmds.try_recv().is_err());
        }
    }
}

#[test]
fn sidebar_shortcuts_act_on_the_visible_price_cards() {
    let (mut app, _) = setup();
    let _ = render_sized(&mut app, 160, 27);
    arrive(&mut app, Ok(snapshot()));
    let order = app.summary_order;
    press(&mut app, KeyCode::Char('f'));
    assert!(app.in_brief());
    assert_eq!(app.summary_order, order.next());
    press(&mut app, KeyCode::Char('x'));
    assert!(!app.in_brief());
    assert_eq!(app.summary_layout, crate::app::SummaryLayout::Heatmap);
}

#[test]
fn an_unavailable_brief_keeps_prices_usable_and_does_not_auto_retry() {
    let (mut app, mut cmds) = setup();
    let _ = render_sized(&mut app, 160, 27);
    app.ensure_alphai_data();
    assert!(matches!(cmds.try_recv(), Ok(alphai::Cmd::FetchBrief(_))));
    arrive(&mut app, Err("API 429".into()));
    let _ = render_sized(&mut app, 160, 27);
    let (card, _) = app.hits.cards[1];
    click(
        &mut app,
        card.x,
        card.y,
        MouseEventKind::Down(MouseButton::Left),
    );
    assert_eq!(app.selected_symbol(), "MSFT");
    press(&mut app, KeyCode::Char('3'));
    press(&mut app, KeyCode::Char('7'));
    let _ = render_sized(&mut app, 160, 27);
    assert!(!app.in_brief());
    app.ensure_alphai_data();
    assert!(cmds.try_recv().is_err());
    press(&mut app, KeyCode::Char('B'));
    press(&mut app, KeyCode::Char('r'));
    app.ensure_alphai_data();
    assert!(matches!(cmds.try_recv(), Ok(alphai::Cmd::FetchBrief(_))));
}

#[test]
fn auto_needs_a_key_and_eligible_symbols_and_respects_saved_price_layouts() {
    use crate::app::SummaryLayout;
    for (layout, key, symbol, expected) in [
        ("auto", false, "AAPL", SummaryLayout::Cards),
        ("auto", true, "^GSPC", SummaryLayout::Cards),
        ("cards", true, "AAPL", SummaryLayout::Cards),
        ("heatmap", true, "AAPL", SummaryLayout::Heatmap),
        ("compare", true, "AAPL", SummaryLayout::Compare),
    ] {
        let config: Config = toml::from_str(&format!(
            "[ui]\ndefault_view='summary'\nsummary_layout='{layout}'"
        ))
        .unwrap();
        let (resolved, warnings) = crate::config::resolve(&config, None);
        assert!(warnings.is_empty());
        let (mut app, mut cmds) = app_with_ui(vec![symbol.into()], resolved.ui);
        app.alphai_enabled = key;
        cache_empty_calendar(&mut app);
        let _ = render_sized(&mut app, 266, 60);
        assert!(!app.in_brief());
        assert_eq!(app.summary_layout, expected);
        app.ensure_alphai_data();
        assert!(cmds.try_recv().is_err());
    }
}

#[test]
fn wide_brief_links_cards_to_events_without_changing_the_summary_cursor() {
    let (mut app, mut cmds) = setup();
    assert!(render_sized(&mut app, 160, 45).contains("Price charts"));
    app.ensure_alphai_data();
    assert!(matches!(cmds.try_recv(), Ok(alphai::Cmd::FetchBrief(_))));
    arrive(&mut app, Ok(snapshot()));
    let frame = render_sized(&mut app, 190, 50);
    for label in [
        "Price charts",
        "First results beat",
        "Top story · MSFT",
        "▶ MSFT  414.50",
    ] {
        assert!(frame.contains(label), "{label}: {frame}");
    }
    assert_eq!(app.hits.cards.len(), 2);
    assert!(!frame.contains("Story bar") && !frame.contains('◆'));
    let story = app.hits.scrolls[0].0;
    let list = app
        .hits
        .lists
        .iter()
        .find(|r| r.kind == ListKind::Brief)
        .unwrap()
        .area;
    assert!(list.bottom() <= story.y && list.x >= story.x && list.right() <= story.right());
    assert!(
        app.hits
            .cards
            .iter()
            .all(|(rect, _)| rect.x >= story.right())
    );
    let (apple, _) = app.hits.cards[0];
    click(
        &mut app,
        apple.x,
        apple.y,
        MouseEventKind::Down(MouseButton::Left),
    );
    assert!(app.in_brief());
    assert_eq!(app.brief.selected, 1);
    assert!(render_sized(&mut app, 160, 45).contains("▶ AAPL  214.50"));
    let (apple, _) = app.hits.cards[0];
    click(&mut app, apple.x, apple.y, MouseEventKind::ScrollDown);
    assert_eq!(app.brief.selected, 2);
    for (w, h) in [(110, 32), (159, 45), (180, 24), (160, 45)] {
        let frame = render_sized(&mut app, w, h);
        assert!(frame.contains("Director buys"), "{frame}");
        assert_eq!(frame.contains("Price charts"), w == 160);
        assert_eq!(app.hits.cards.is_empty(), w != 160);
        assert_eq!(app.focused_symbol(), "MSFT");
        app.ensure_alphai_data();
    }
    assert!(cmds.try_recv().is_err());
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.selected_symbol(), "AAPL");
}

#[test]
fn shared_story_follows_the_clicked_listing_across_refresh_and_into_chart() {
    let choose_msft = |app: &mut App| {
        let _ = render_sized(app, 160, 45);
        let (card, _) = app.hits.cards[1];
        click(app, card.x, card.y, MouseEventKind::Down(MouseButton::Left));
    };
    for matched in ["MSFT", "MSFT.DE"] {
        let (mut app, _) = setup();
        press(&mut app, KeyCode::Char('B'));
        let mut data = snapshot();
        data.events[0].matched_tickers = vec!["AAPL".into(), matched.into()];
        if matched != "MSFT" {
            data.events[0].listing_matches.push(brief::ListingMatch {
                requested_ticker: "MSFT".into(),
                matched_ticker: matched.into(),
            });
        }
        arrive(&mut app, Ok(data.clone()));
        assert_eq!(app.focused_symbol(), "AAPL");
        choose_msft(&mut app);
        assert_eq!(app.brief.selected, 0);
        let frame = render_sized(&mut app, 160, 45);
        let rail = frame.lines().nth(1).unwrap();
        assert!(rail.trim_start().starts_with("MSFT "));
        assert!(frame.contains("Top story · MSFT") && frame.contains("▶ MSFT  414.50"));
        let (label, _) = frame
            .lines()
            .find_map(|line| line.split_once("Cloud growth"))
            .unwrap();
        assert!(label.contains("▶ MSFT"));
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Up);
        assert_eq!(app.focused_symbol(), "AAPL");

        choose_msft(&mut app);
        data.events.swap(0, 1);
        // An earlier event for the same ticker must not steal the selected story.
        data.events[0].matched_tickers = vec!["MSFT".into()];
        arrive(&mut app, Ok(data.clone()));
        assert_eq!(app.brief.selected, 1);
        assert_eq!(app.focused_symbol(), "MSFT");
        data.events[1].matched_tickers.truncate(1);
        arrive(&mut app, Ok(data.clone()));
        assert_eq!(app.focused_symbol(), "AAPL");
        data.events[1].matched_tickers.push(matched.into());
        arrive(&mut app, Ok(data));
        assert_eq!(app.focused_symbol(), "AAPL");
        choose_msft(&mut app);
        assert_eq!(app.brief.selected, 1);
        assert_eq!(app.focused_symbol(), "MSFT");
        assert_eq!(app.selected_symbol(), "AAPL");
        press(&mut app, KeyCode::Char('4'));
        assert_eq!(app.selected_symbol(), "MSFT");
    }
}

#[test]
fn sidebar_reserves_section_headers_and_keeps_three_price_cards() {
    let (mut app, _) = setup();
    app.symbols.push("NVDA".into());
    press(&mut app, KeyCode::Char('B'));
    let mut data = snapshot();
    data.events[0].title = "Market news ".repeat(12);
    data.events = vec![data.events[0].clone(); 8];
    arrive(&mut app, Ok(data));
    app.brief.select(9);
    for height in 27..=36 {
        let frame = render_sized(&mut app, 160, height);
        assert!(
            frame.contains("Price charts") && frame.contains("▶ AAPL"),
            "{frame}"
        );
        assert_eq!(app.hits.cards.len(), 3);
        assert!(app.hits.cards.iter().all(|(rect, _)| rect.height >= 7));
        let detail = app.hits.scrolls[0].0;
        let visible = app
            .hits
            .lists
            .iter()
            .filter(|hit| hit.kind == ListKind::Brief);
        assert!(visible.clone().any(|hit| hit.first == 9));
        for hit in visible {
            assert!(hit.area.bottom() < detail.y, "{frame}");
        }
    }
}

#[test]
fn long_watchlist_tracks_the_selected_brief_ticker_and_handles_missing_events() {
    let (mut app, _) = setup();
    app.symbols.splice(1..1, (0..60).map(|i| format!("T{i}")));
    press(&mut app, KeyCode::Char('B'));
    arrive(&mut app, Ok(snapshot()));
    let frame = render_sized(&mut app, 170, 35);
    assert!(frame.contains("Watchlist · 62 tickers"), "{frame}");
    assert_eq!(app.hits.cards.last().unwrap().1, 61);
    let (other, _) = app.hits.cards[0];
    click(
        &mut app,
        other.x,
        other.y,
        MouseEventKind::Down(MouseButton::Left),
    );
    assert!(app.in_brief());
    assert!(app.notice().unwrap().contains("No entry"));
    press(&mut app, KeyCode::Down);
    let _ = render_sized(&mut app, 170, 35);
    assert_eq!(app.hits.cards[0].1, 0);
    assert_eq!(app.focused_symbol(), "AAPL");
}

#[test]
fn explicit_open_only_one_call_no_poll_even_past_ttl() {
    let (mut app, mut cmds) = setup();
    app.positions.push(Position {
        symbol: "TSLA".into(),
        qty: 123.,
        avg_price: 456.,
    });
    cache_empty_calendar(&mut app);
    for _ in 0..3 {
        press(&mut app, KeyCode::Char('x'));
        app.ensure_alphai_data();
    }
    assert!(cmds.try_recv().is_err());
    press(&mut app, KeyCode::Char('B'));
    app.ensure_alphai_data();
    assert!(
        matches!(cmds.try_recv(), Ok(alphai::Cmd::FetchBrief(list)) if list == ["AAPL","MSFT"])
    );
    press(&mut app, KeyCode::Char('r'));
    app.ensure_alphai_data();
    assert!(cmds.try_recv().is_err());
    arrive(&mut app, Ok(snapshot()));
    for key in [
        KeyCode::Down,
        KeyCode::Right,
        KeyCode::Left,
        KeyCode::Esc,
        KeyCode::Char('B'),
    ] {
        press(&mut app, key);
        app.ensure_alphai_data();
    }
    let later = Instant::now() + app.alphai_ttl * 2;
    app.ensure_alphai_data_at(app.now(), later);
    assert!(cmds.try_recv().is_err());
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char('B'));
    app.ensure_alphai_data_at(app.now(), later);
    assert!(matches!(cmds.try_recv(), Ok(alphai::Cmd::FetchBrief(_))));
    assert!(cmds.try_recv().is_err());
}

#[test]
fn retry_keeps_the_last_success_and_cursor_follows_uid() {
    let (mut app, mut cmds) = setup();
    press(&mut app, KeyCode::Char('B'));
    arrive(&mut app, Ok(snapshot()));
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Char('r'));
    app.ensure_alphai_data();
    assert!(matches!(cmds.try_recv(), Ok(alphai::Cmd::FetchBrief(_))));
    arrive(&mut app, Err("API 429".into()));
    let screen = render_sized(&mut app, 110, 32);
    assert!(
        screen.contains("Refresh failed")
            && screen.contains("API 429")
            && screen.contains("▶ AAPL"),
        "{screen}"
    );
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char('B'));
    app.ensure_alphai_data();
    assert!(cmds.try_recv().is_err());
    press(&mut app, KeyCode::Char('r'));
    app.ensure_alphai_data();
    assert!(matches!(cmds.try_recv(), Ok(alphai::Cmd::FetchBrief(_))));
    let mut reordered = snapshot();
    reordered.events.reverse();
    arrive(&mut app, Ok(reordered));
    assert_eq!(app.brief.selected, 0);
    assert_eq!(app.focused_symbol(), "AAPL");
    assert!(!app.alphai_errors.contains_key(brief::KEY));
}

#[test]
fn old_list_and_old_key_cannot_supply_a_new_brief() {
    let (mut app, mut cmds) = setup();
    press(&mut app, KeyCode::Char('B'));
    app.ensure_alphai_data();
    let Ok(alphai::Cmd::FetchBrief(tickers)) = cmds.try_recv() else {
        panic!()
    };
    press(&mut app, KeyCode::Char('d'));
    assert_eq!(app.symbols, ["AAPL", "MSFT"], "no focused event yet");
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char('d'));
    assert!(!app.in_brief());
    cache_empty_calendar(&mut app);
    press(&mut app, KeyCode::Char('B'));
    app.apply_alphai(alphai::Event::Brief {
        tickers,
        result: Err("old".into()),
    });
    app.ensure_alphai_data();
    assert!(matches!(cmds.try_recv(), Ok(alphai::Cmd::FetchBrief(list)) if list == ["MSFT"]));
    app.change_alphai_key(Some("another-key".into()));
    arrive(&mut app, Ok(snapshot()));
    assert!(app.brief.data.is_none());
    assert!(matches!(cmds.try_recv(), Ok(alphai::Cmd::SetKey(_))));
    app.apply_alphai(alphai::Event::KeyChanged);
    app.ensure_alphai_data();
    assert!(matches!(cmds.try_recv(), Ok(alphai::Cmd::FetchBrief(_))));
}

#[test]
fn a_refresh_after_an_edit_waits_for_the_previous_list_once() {
    let (mut app, mut cmds) = setup();
    press(&mut app, KeyCode::Char('B'));
    app.ensure_alphai_data();
    let Ok(alphai::Cmd::FetchBrief(tickers)) = cmds.try_recv() else {
        panic!()
    };
    for c in "aNVDA".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    press(&mut app, KeyCode::Enter);
    cache_empty_calendar(&mut app);
    assert!(app.brief_needs_refresh());
    for _ in 0..2 {
        press(&mut app, KeyCode::Char('r'));
        app.ensure_alphai_data();
        assert!(cmds.try_recv().is_err());
    }
    app.apply_alphai(alphai::Event::Brief {
        tickers,
        result: Err("old".into()),
    });
    app.ensure_alphai_data();
    assert!(
        matches!(cmds.try_recv(), Ok(alphai::Cmd::FetchBrief(list)) if list==["AAPL","MSFT","NVDA"])
    );
    assert!(!app.alphai_errors.contains_key(brief::KEY));
    app.ensure_alphai_data();
    assert!(cmds.try_recv().is_err());
}

#[test]
fn no_key_connects_and_unsupported_symbols_are_not_requested() {
    let (mut app, mut cmds) = setup();
    app.alphai_enabled = false;
    press(&mut app, KeyCode::Char('B'));
    app.ensure_alphai_data();
    assert!(render(&mut app).contains("Connect AlphAI"));
    press(&mut app, KeyCode::Enter);
    assert!(app.prompt.open && matches!(app.prompt.kind, PromptKind::AlphaiKey));
    press(&mut app, KeyCode::Esc);
    app.alphai_enabled = true;
    app.symbols = vec!["^GSPC".into()];
    app.ensure_alphai_data();
    assert!(render(&mut app).contains("No watchlist symbols"));
    assert!(cmds.try_recv().is_err());
}

#[test]
fn list_details_chart_and_rail_move_together() {
    let (mut app, _) = setup();
    app.positions.push(Position {
        symbol: "AAPL".into(),
        qty: 10.,
        avg_price: 101.,
    });
    let _ = render_sized(&mut app, 110, 32);
    let button = app
        .hits
        .buttons
        .iter()
        .find(|(_, b)| *b == Button::Key(Action::Brief))
        .unwrap()
        .0;
    click(
        &mut app,
        button.x,
        button.y,
        MouseEventKind::Down(MouseButton::Left),
    );
    assert!(app.in_brief());
    arrive(&mut app, Ok(snapshot()));
    let screen = render_sized(&mut app, 110, 32);
    for label in [
        "Morning Brief",
        "Portfolio today +145.00 USD",
        "Top news",
        "SEC filings",
        "Confirmed earnings",
        "Cloud growth",
        "First results beat",
        "score 9/10",
        "◆",
        "Story bar",
        "▶ MSFT",
    ] {
        assert!(screen.contains(label), "{label}: {screen}");
    }
    assert!(screen.lines().nth(1).unwrap().contains("MSFT"));
    let row = app
        .hits
        .lists
        .iter()
        .find(|l| l.kind == ListKind::Brief && l.first == 1)
        .unwrap()
        .area;
    click(
        &mut app,
        row.x,
        row.y,
        MouseEventKind::Down(MouseButton::Left),
    );
    assert_eq!(app.focused_symbol(), "AAPL");
    click(&mut app, row.x, row.y, MouseEventKind::ScrollDown);
    assert_eq!(app.focused_symbol(), "MSFT");
    assert!(render_sized(&mut app, 80, 24).contains("Form 4"));
    press(&mut app, KeyCode::Enter);
    assert_eq!(
        crate::app::opened_urls(),
        ["https://example.test/filing?utm_source=alphai-tui"]
    );
    press(&mut app, KeyCode::Right);
    assert_eq!(app.focused_symbol(), "AAPL");
    assert!(render_sized(&mut app, 80, 24).contains("Friday, December 1, 2023"));
    press(&mut app, KeyCode::Right);
    assert_eq!(app.brief.selected, 0);
    press(&mut app, KeyCode::Left);
    assert_eq!(app.brief.selected, 3);
    press(&mut app, KeyCode::Left);
    press(&mut app, KeyCode::Char('4'));
    assert_eq!(app.selected_symbol(), "MSFT");
    press(&mut app, KeyCode::Char('7'));
    assert!(!app.in_brief());
}

#[test]
fn scroll_and_click_tracks_long_summaries_and_the_preferred_link() {
    let (mut app, _) = setup();
    let mut data = snapshot();
    data.events[0].summary = "A headline with a long follow-up. ".repeat(45);
    press(&mut app, KeyCode::Char('B'));
    arrive(&mut app, Ok(data.clone()));
    let _ = render_sized(&mut app, 80, 24);
    let url = app.brief_url().unwrap();
    assert!(url.starts_with("https://alphai.io/news/article/"));
    let hit = app
        .hits
        .links
        .iter()
        .find(|hit| hit.target == url)
        .unwrap()
        .area;
    // A link opens the browser without scheduling a repaint.
    assert!(!app.handle_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: hit.x,
        row: hit.y,
        modifiers: KeyModifiers::NONE,
    }));
    assert_eq!(crate::app::opened_urls(), [url]);
    press(&mut app, KeyCode::PageDown);
    let _ = render_sized(&mut app, 80, 24);
    assert!(app.brief.scroll > 0 && app.hits.links.is_empty());
    let offset = app.brief.scroll;
    arrive(&mut app, Ok(data));
    let _ = render_sized(&mut app, 80, 24);
    assert_eq!(app.brief.scroll, offset);
    press(&mut app, KeyCode::Down);
    assert_eq!(app.brief.scroll, 0);
    app.config.news_open = Some("original".into());
    assert_eq!(
        app.brief_url().unwrap(),
        "https://example.test/filing?utm_source=alphai-tui"
    );
}

#[test]
fn long_list_keeps_the_last_row_visible_and_discloses_partial_coverage() {
    let (mut app, _) = setup();
    let mut data = snapshot();
    data.events = vec![data.events[0].clone(); 20];
    data.events_truncated = true;
    data.unknown_tickers = vec!["BAD".into()];
    data.filings_truncated = true;
    press(&mut app, KeyCode::Char('B'));
    arrive(&mut app, Ok(data));
    for _ in 0..25 {
        press(&mut app, KeyCode::Down);
    }
    for (w, h) in [
        (160, 45),
        (110, 32),
        (80, 24),
        (55, 19),
        (38, 12),
        (18, 8),
        (3, 3),
    ] {
        let screen = render_sized(&mut app, w, h);
        if w >= 38 {
            assert!(screen.contains("▶ AAPL"), "{screen}");
        }
        if w >= 80 {
            for label in ["unknown: BAD", "top news only", "top filings only"] {
                assert!(screen.contains(label), "{screen}");
            }
        }
    }
}

#[test]
fn clicking_a_visible_story_keeps_it_under_the_pointer() {
    let (mut app, _) = setup();
    let mut data = snapshot();
    data.events = vec![data.events[0].clone(); 20];
    press(&mut app, KeyCode::Char('B'));
    arrive(&mut app, Ok(data));
    app.brief.select(19);
    let _ = render_sized(&mut app, 80, 18);
    let row = |app: &App| {
        app.hits
            .lists
            .iter()
            .find(|hit| hit.kind == ListKind::Brief && hit.first == 15)
            .unwrap()
            .area
    };
    let target = row(&app);
    click(
        &mut app,
        target.x,
        target.y,
        MouseEventKind::Down(MouseButton::Left),
    );
    let _ = render_sized(&mut app, 80, 18);
    assert_eq!(app.brief.selected, 15);
    assert_eq!(row(&app), target);
}

#[test]
fn no_dates_or_news_is_a_success_and_currencies_do_not_mix() {
    let (mut app, _) = setup();
    for symbol in ["AAPL", "MSFT"] {
        app.positions.push(Position {
            symbol: symbol.into(),
            qty: 10.,
            avg_price: 99.,
        });
    }
    app.data.get_mut("MSFT").unwrap().quote.currency = Some("EUR".into());
    press(&mut app, KeyCode::Char('B'));
    arrive(&mut app, Ok(Snapshot::default()));
    for (width, height) in [(110, 32), (160, 45), (266, 60)] {
        let screen = render_sized(&mut app, width, height);
        assert!(
            screen.contains("Portfolio today +145.00 EUR · +145.00 USD")
                && screen.contains("No news or SEC filings"),
            "{screen}"
        );
    }
}

#[test]
fn any_section_can_be_the_only_one_and_the_cursor_never_scrolls_off() {
    let (mut app, _) = setup();
    press(&mut app, KeyCode::Char('B'));
    let mut data = snapshot();
    data.events.clear();
    data.filings.clear();
    arrive(&mut app, Ok(data));
    for key in [KeyCode::Left, KeyCode::Right, KeyCode::Down] {
        press(&mut app, key);
        assert_eq!(app.brief.selected, 0);
    }
    assert!(app.brief_url().is_none());
    let mut data = snapshot();
    data.events = vec![data.events[0].clone(); 13];
    data.filings = vec![data.filings[0].clone(); 6];
    data.upcoming_earnings = vec![data.upcoming_earnings[0].clone(); 8];
    arrive(&mut app, Ok(data));
    for i in 0..27 {
        app.brief.select(i);
        for (w, h) in [(80, 24), (58, 18), (110, 12)] {
            let frame = render_sized(&mut app, w, h);
            assert!(
                app.hits
                    .lists
                    .iter()
                    .any(|r| r.kind == ListKind::Brief && r.first == i),
                "{i} hidden: {frame}"
            );
        }
    }
}

#[test]
fn the_brief_uses_the_bound_key_and_every_theme() {
    use crate::theme::{PRESETS, Panels};
    let (mut app, _) = setup();
    app.keymap = crate::keymap::Keymap::from_config([("brief", vec!["u"])], &mut vec![]);
    press(&mut app, KeyCode::Char('B'));
    assert!(!app.in_brief());
    let frame = render_sized(&mut app, 110, 32);
    assert!(frame.contains(" u  brief"), "{frame}");
    press(&mut app, KeyCode::Char('u'));
    arrive(&mut app, Ok(snapshot()));
    for (name, theme) in PRESETS.iter().skip(1) {
        app.theme = *theme;
        for panels in Panels::ALL {
            app.theme.panels = panels;
            let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
            terminal.draw(|f| ui::draw(f, &mut app)).unwrap();
            super::themes::assert_explicit_colors(
                terminal.backend().buffer(),
                &format!("{name}, {panels:?}, brief"),
            );
        }
    }
}

#[test]
fn edits_keep_the_brief_open_and_only_a_new_request_needs_refresh() {
    let (mut app, mut cmds) = setup();
    press(&mut app, KeyCode::Char('B'));
    arrive(&mut app, Ok(snapshot()));
    for symbol in ["^GSPC", "NVDA"] {
        press(&mut app, KeyCode::Char('a'));
        for c in symbol.chars() {
            press(&mut app, KeyCode::Char(c));
        }
        press(&mut app, KeyCode::Enter);
        assert!(app.symbols.iter().any(|s| s == symbol));
        assert!(app.in_brief());
        cache_empty_calendar(&mut app);
        app.ensure_alphai_data();
        assert!(cmds.try_recv().is_err());
        let screen = render_sized(&mut app, 110, 32);
        if symbol == "^GSPC" {
            assert!(screen.contains("Cloud growth"), "{screen}");
        } else {
            assert!(screen.contains("Watchlist changed"), "{screen}");
        }
    }
    press(&mut app, KeyCode::Char('r'));
    app.ensure_alphai_data();
    assert!(
        matches!(cmds.try_recv(), Ok(alphai::Cmd::FetchBrief(list)) if list==["AAPL","MSFT","NVDA"])
    );
}
