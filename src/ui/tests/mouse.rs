//! The mouse acts on what the last frame drew: every test renders first,
//! then reads the recorded regions back and clicks or scrolls inside them.

use super::*;
use crate::app::opened_urls;
use crate::ui::hits::{Button, ListHit, ListKind, Modal};
use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

fn draw(app: &mut App, width: u16, height: u16) {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|f| ui::draw(f, app)).unwrap();
}

fn event(kind: MouseEventKind, x: u16, y: u16) -> MouseEvent {
    MouseEvent {
        kind,
        column: x,
        row: y,
        modifiers: KeyModifiers::NONE,
    }
}

fn click(app: &mut App, x: u16, y: u16) -> bool {
    app.handle_mouse(event(MouseEventKind::Down(MouseButton::Left), x, y))
}

fn wheel(app: &mut App, x: u16, y: u16, down: bool) -> bool {
    let kind = if down {
        MouseEventKind::ScrollDown
    } else {
        MouseEventKind::ScrollUp
    };
    app.handle_mouse(event(kind, x, y))
}

fn list(app: &App, kind: ListKind) -> ListHit {
    app.hits
        .lists
        .iter()
        .find(|l| l.kind == kind)
        .cloned()
        .unwrap_or_else(|| panic!("no {kind:?} list recorded: {:?}", app.hits.lists))
}

/// What the frame shows on `area`, to check a region against the text it
/// claims rather than against the arithmetic that placed it.
fn under(screen: &str, area: ratatui::layout::Rect) -> String {
    assert_eq!(area.height, 1, "{area:?}");
    let row = screen.lines().nth(area.y.into()).unwrap_or_default();
    let cells = row.chars().skip(area.x.into());
    cells.take(area.width.into()).collect()
}

/// Clicks the key a hint line names as `text`.
#[track_caller]
fn click_hint(app: &mut App, on: Option<Modal>, screen: &str, text: &str) -> bool {
    let area = app
        .hits
        .keys
        .iter()
        .find(|k| k.on == on && under(screen, k.area) == text)
        .unwrap_or_else(|| panic!("no {text:?} in {:?}:\n{screen}", app.hits.keys))
        .area;
    click(app, area.right() - 1, area.y)
}

/// The links `on` shows, as their text on screen and the page behind it.
fn links(app: &App, on: Option<Modal>, screen: &str) -> Vec<(String, String)> {
    let hits = app.hits.links.iter().filter(|l| l.on == on);
    hits.map(|l| (under(screen, l.area), l.target.clone()))
        .collect()
}

/// Clicks a link by its text; what the browser would have been given.
#[track_caller]
fn click_link(app: &mut App, on: Option<Modal>, screen: &str, text: &str) -> Vec<String> {
    let area = app
        .hits
        .links
        .iter()
        .find(|l| l.on == on && under(screen, l.area) == text)
        .unwrap_or_else(|| panic!("no {text:?} in {:?}:\n{screen}", app.hits.links))
        .area;
    opened_urls();
    click(app, area.x, area.y);
    opened_urls()
}

const ORIGINAL: &str = "https://example.com/a?utm_source=alphai-tui";

/// `news_app` with pages behind the first article on both sites, under a
/// title too long for one row of any card.
fn linked_app(view: ui::ViewId) -> App {
    let (mut app, _cmds) = news_app(view);
    let bundle = app.feeds.get_mut("AAPL").unwrap();
    let a = &mut bundle.articles[0].original;
    a.uid = "abc123".into();
    a.title = "Apple beats expectations on every line of the quarter and raises the outlook \
               for the year while its services arm sets another record for the company it bought last spring"
        .into();
    app
}

/// A frame with three articles in the AAPL feed and a page behind them.
fn news_app(view: ui::ViewId) -> (App, tokio::sync::mpsc::UnboundedReceiver<alphai::Cmd>) {
    let (mut app, cmds) = empty_app_with_cmds(vec!["AAPL".into(), "MSFT".into()]);
    cache_empty_calendar(&mut app);
    app.view_idx = ui::view_index(view);
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(
            vec![
                article("Apple beats expectations", "AAPL", 9, "positive"),
                article("A supplier walks away", "AAPL", 8, "negative"),
                article("Buyback extended", "AAPL", 7, "positive"),
            ],
            None,
            Some("cur1".into()),
        ),
    );
    (app, cmds)
}

#[test]
fn header_pills_switch_views_and_rail_peers_select_tickers() {
    let mut app = fake_app();
    draw(&mut app, 160, 40);
    assert_eq!(app.hits.pills.len(), ui::VIEWS.len());
    let news = ui::view_index(ui::ViewId::News);
    let (pill, idx) = app.hits.pills[news];
    assert_eq!(idx, news);
    assert!(click(&mut app, pill.x + 1, pill.y));
    assert_eq!(app.view_id(), ui::ViewId::News);

    // The rail lists the other tickers; MSFT is the only peer of AAPL.
    draw(&mut app, 160, 40);
    let (peer, idx) = app.hits.peers[0];
    assert_eq!(idx, 1);
    assert!(click(&mut app, peer.x + peer.width - 1, peer.y));
    assert_eq!(app.selected_symbol(), "MSFT");
    // Nothing else sits on the header or rail rows: a click there is inert.
    assert!(!click(&mut app, 0, 1));
    assert_eq!(app.selected_symbol(), "MSFT");
}

#[test]
fn watchlist_rows_take_clicks_and_the_wheel() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Table);
    draw(&mut app, 100, 30);
    let rows = list(&app, ListKind::Watchlist);
    assert_eq!(rows.first, 0);
    assert!(click(&mut app, rows.area.x + 3, rows.area.y + 1));
    assert_eq!(app.selected, 1);
    // Blank rows under a short list select nothing.
    assert!(!click(&mut app, rows.area.x + 3, rows.area.y + 5));
    assert_eq!(app.selected, 1);
    assert!(wheel(&mut app, rows.area.x, rows.area.y, false));
    assert_eq!(app.selected, 0);
    for _ in 0..3 {
        wheel(&mut app, rows.area.x, rows.area.y, true);
    }
    assert_eq!(app.selected, 1, "the wheel stops at the last ticker");
    // The chart beside it is not a list: the wheel there does nothing, and
    // in particular never changes the preset.
    let (range, interval) = (app.range, app.interval);
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    draw(&mut app, 100, 30);
    assert!(!wheel(&mut app, 50, 15, true));
    assert_eq!((app.range, app.interval), (range, interval));
}

#[test]
fn feed_rows_select_then_open_and_the_wheel_never_pages() {
    let (mut app, mut cmds) = news_app(ui::ViewId::News);
    draw(&mut app, 160, 40);
    while cmds.try_recv().is_ok() {}
    let rows = list(&app, ListKind::Feed);
    assert!(click(&mut app, rows.area.x + 4, rows.area.y + 2));
    assert_eq!(app.news_selected, 2);
    assert!(!app.article_overlay.open);
    // The selected row again opens it, the way v does.
    assert!(click(&mut app, rows.area.x + 4, rows.area.y + 2));
    assert!(app.article_overlay.open);
    press(&mut app, KeyCode::Esc);
    assert!(!app.article_overlay.open);
    // Past the loaded rows: nothing selected, nothing fetched.
    assert!(!click(&mut app, rows.area.x + 4, rows.area.y + 3));
    assert_eq!(app.news_selected, 2);
    assert!(!wheel(&mut app, rows.area.x, rows.area.y, true));
    assert_eq!(app.news_selected, 2);
    assert!(cmds.try_recv().is_err(), "the wheel paged the feed");
    assert!(wheel(&mut app, rows.area.x, rows.area.y, false));
    assert_eq!(app.news_selected, 1);

    // The card pane beside the list scrolls by lines, not by rows.
    let (card, _) = app
        .hits
        .scrolls
        .iter()
        .find(|(_, s)| *s == crate::ui::hits::Scroll::Card)
        .copied()
        .expect("card pane recorded");
    assert!(wheel(&mut app, card.x + 2, card.y + 2, true));
    assert_eq!(app.card_scroll, 3);
    assert_eq!(app.news_selected, 1, "the card's wheel moved the list");
}

#[test]
fn split_strip_clicks_select_a_story_and_then_open_it() {
    let (mut app, mut cmds) = news_app(ui::ViewId::Split);
    app.split_layout = crate::app::SplitLayout::Overview;
    draw(&mut app, 160, 40);
    while cmds.try_recv().is_ok() {}
    let strip = list(&app, ListKind::NewsStrip);
    // Every row is on screen, so the wheel has nothing to move there.
    assert!(!wheel(&mut app, strip.area.x, strip.area.y, true));
    assert!(click(&mut app, strip.area.x + 4, strip.area.y + 1));
    assert_eq!(app.view_id(), ui::ViewId::Split);
    assert!(app.split_news && !app.article_overlay.open);
    assert_eq!(app.news_selected, 1);
    // With the arrows there the wheel moves them, inside the loaded rows.
    draw(&mut app, 160, 40);
    assert!(wheel(&mut app, strip.area.x, strip.area.y, true));
    assert_eq!(app.news_selected, 2);
    assert!(!wheel(&mut app, strip.area.x, strip.area.y, true));
    assert!(click(&mut app, strip.area.x + 4, strip.area.y + 2));
    assert!(app.article_overlay.open);
    assert!(cmds.try_recv().is_err(), "the mouse requested a feed");
}

/// A click on a ticker takes the arrows back, on the selected one too.
#[test]
fn a_click_on_the_watchlist_takes_the_arrows_from_the_news() {
    let (mut app, _cmds) = news_app(ui::ViewId::Split);
    for layout in crate::app::SplitLayout::ALL {
        app.split_layout = layout;
        draw(&mut app, 160, 40);
        press(&mut app, KeyCode::Left);
        press(&mut app, KeyCode::Down);
        assert_eq!((app.split_news, app.news_selected), (true, 1));
        draw(&mut app, 160, 40);
        let (x, y) = match app.hits.cards.first() {
            Some((card, _)) => (card.x + 3, card.y),
            None => {
                let rows = list(&app, ListKind::Watchlist);
                (rows.area.x + 3, rows.area.y)
            }
        };
        assert!(click(&mut app, x, y));
        assert_eq!((app.split_news, app.news_selected), (false, 0));
        assert_eq!(app.selected_symbol(), "AAPL");
    }
}

#[test]
fn summary_cards_and_portfolio_rows_select_on_click() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Summary);
    draw(&mut app, 120, 40);
    let (card, idx) = app.hits.cards[1];
    assert_eq!(idx, 1);
    assert!(click(&mut app, card.x + 2, card.y + 2));
    assert_eq!(app.selected, 1);
    assert!(wheel(&mut app, card.x + 2, card.y + 2, false));
    assert_eq!(app.selected, 0);

    app.positions = vec![
        Position {
            symbol: "MSFT".into(),
            qty: 2.0,
            avg_price: 300.0,
        },
        Position {
            symbol: "AAPL".into(),
            qty: 5.0,
            avg_price: 150.0,
        },
    ];
    app.view_idx = ui::view_index(ui::ViewId::Portfolio);
    draw(&mut app, 120, 40);
    let rows = list(&app, ListKind::Portfolio);
    assert!(click(&mut app, rows.area.x + 3, rows.area.y + 1));
    assert_eq!(app.portfolio_selected, 1);
    assert_eq!(app.selected_symbol(), "AAPL", "the rail follows the row");
    // The totals row is not a holding.
    assert!(!click(&mut app, rows.area.x + 3, rows.area.y + 2));
    assert_eq!(app.portfolio_selected, 1);
    assert!(wheel(&mut app, rows.area.x, rows.area.y, false));
    assert_eq!(app.portfolio_selected, 0);
    assert_eq!(app.selected_symbol(), "MSFT");
}

#[test]
fn portfolio_focus_follows_a_click_on_a_rail_ticker() {
    let mut app = held_app();
    press(&mut app, KeyCode::Char('8'));
    draw(&mut app, 220, 40);
    let (peer, idx) = app.hits.peers[0];
    assert_eq!(idx, 1);
    assert!(click(&mut app, peer.x, peer.y));
    assert_eq!(app.focused_symbol(), "MSFT");
    press(&mut app, KeyCode::Char('2'));
    assert_eq!(app.news_cache_key(), "MSFT");
}

#[test]
fn portfolio_focus_survives_a_tab_click_until_a_watchlist_row_is_picked() {
    let mut app = held_app();
    app.positions[1].symbol = "AMD".into();
    app.split_layout = crate::app::SplitLayout::Overview;
    press(&mut app, KeyCode::Char('8'));
    draw(&mut app, 120, 40);
    let rows = list(&app, ListKind::Portfolio);
    assert!(click(&mut app, rows.area.x + 3, rows.area.y + 1));
    let (pill, _) = app.hits.pills[ui::view_index(ui::ViewId::Split)];
    assert!(click(&mut app, pill.x + 1, pill.y));
    draw(&mut app, 120, 40);
    assert_eq!(app.news_cache_key(), "AMD");
    assert_eq!(app.table_state.selected(), None);
    let watch = list(&app, ListKind::Watchlist);
    assert!(click(&mut app, watch.area.x + 3, watch.area.y));
    assert_eq!(app.selected_symbol(), "AAPL");
}

#[test]
fn reading_overlays_scroll_with_the_wheel_and_close_on_a_click_outside() {
    let mut app = fake_app();
    press(&mut app, KeyCode::Char('?'));
    draw(&mut app, 100, 30);
    let (modal, _) = app.hits.modal.expect("help recorded");
    assert!(
        wheel(&mut app, 0, 0, true),
        "the overlay takes the wheel anywhere"
    );
    assert_eq!(app.help.scroll, 3);
    assert!(!click(&mut app, modal.x + 2, modal.y + 2));
    assert!(app.help.open, "a click inside is not a close");
    assert!(click(&mut app, 0, 0));
    assert!(!app.help.open);

    let (mut app, _cmds) = news_app(ui::ViewId::News);
    press(&mut app, KeyCode::Char('v'));
    draw(&mut app, 160, 40);
    assert!(app.article_overlay.open);
    assert!(wheel(&mut app, 80, 20, true));
    assert_eq!(app.article_overlay.scroll, 3);
    let (modal, _) = app.hits.modal.expect("article recorded");
    assert!(click(&mut app, modal.x, modal.y.saturating_sub(1)));
    assert!(!app.article_overlay.open);
}

#[test]
fn forms_keep_their_text_and_pick_rows_on_click() {
    // The add-ticker prompt ignores the mouse altogether: a click on the
    // terminal to focus it must not throw the line away.
    let mut app = fake_app();
    press(&mut app, KeyCode::Char('a'));
    press(&mut app, KeyCode::Char('N'));
    draw(&mut app, 100, 30);
    assert!(!click(&mut app, 0, 0));
    assert!(!wheel(&mut app, 50, 15, true));
    assert!(app.prompt.open);
    assert_eq!(app.prompt.input, "N");
    press(&mut app, KeyCode::Esc);

    // The ticker search: a click on a result selects it.
    press(&mut app, KeyCode::Char('/'));
    draw(&mut app, 100, 30);
    let rows = list(&app, ListKind::TickerSearch);
    assert!(
        !click(&mut app, 0, 0),
        "outside the box: nothing, not a cancel"
    );
    assert!(app.ticker_search.open);
    assert!(wheel(&mut app, rows.area.x + 2, rows.area.y, true));
    assert_eq!(app.ticker_search.selected, Some(1), "the wheel only moves");
    assert!(app.ticker_search.open);
    assert_eq!(app.selected_symbol(), "AAPL");
    assert!(wheel(&mut app, rows.area.x + 2, rows.area.y, false));
    assert!(click(&mut app, rows.area.x + 2, rows.area.y + 1));
    assert!(!app.ticker_search.open);
    assert_eq!(app.selected_symbol(), "MSFT");

    // What was typed into it survives a click that misses the box.
    press(&mut app, KeyCode::Char('/'));
    for c in "aap".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    draw(&mut app, 100, 30);
    assert!(!click(&mut app, 0, 0));
    assert!(app.ticker_search.open);
    assert_eq!(app.ticker_search.input, "aap");
    press(&mut app, KeyCode::Esc);

    // The category picker: a click on a row moves the cursor there and
    // toggles it, like space; the wheel only moves.
    let (mut app, _cmds) = news_app(ui::ViewId::News);
    press(&mut app, KeyCode::Char('C'));
    draw(&mut app, 100, 30);
    let rows = list(&app, ListKind::Categories);
    assert!(click(&mut app, rows.area.x + 2, rows.area.y + 3));
    assert_eq!(app.category_picker.cursor, 3);
    assert!(!app.category_picker.draft.shows(3));
    assert!(wheel(&mut app, 0, 0, true));
    assert_eq!(app.category_picker.cursor, 4);
    assert!(!app.category_picker.draft.shows(3));
    assert!(app.category_picker.draft.shows(4));

    // Settings: the wheel walks the rows, a click outside changes nothing.
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char('s'));
    draw(&mut app, 100, 40);
    assert!(wheel(&mut app, 50, 20, true));
    assert_eq!(app.settings.cursor, 1);
    assert!(!click(&mut app, 0, 0));
    assert!(app.settings.open);
}

#[test]
fn the_mouse_key_and_the_settings_row_hand_the_mouse_back() {
    let mut app = fake_app();
    assert!(app.mouse);
    press(&mut app, KeyCode::Char('M'));
    assert!(!app.mouse);
    assert!(app.notice().is_some_and(|n| n.contains("Mouse off")));
    draw(&mut app, 100, 30);
    let (pill, _) = app.hits.pills[ui::view_index(ui::ViewId::News)];
    assert!(!click(&mut app, pill.x, pill.y), "off means off");
    assert_eq!(app.view_id(), ui::ViewId::Split);
    press(&mut app, KeyCode::Char('M'));
    assert!(app.mouse);

    press(&mut app, KeyCode::Char('s'));
    app.settings.cursor = settings_rows()
        .iter()
        .position(|r| matches!(r, SettingsRow::Mouse))
        .unwrap();
    press(&mut app, KeyCode::Right);
    assert!(!app.mouse, "the row applies live");
    let cfg = app.settings_merged_config();
    assert_eq!(cfg.ui.as_ref().and_then(|ui| ui.mouse), Some(false));
    press(&mut app, KeyCode::Left);
    assert!(app.mouse);
    let cfg = app.settings_merged_config();
    assert_eq!(
        cfg.ui.as_ref().and_then(|ui| ui.mouse),
        None,
        "on is the default"
    );
    let screen = render_sized(&mut app, 100, 40);
    assert!(screen.contains("Mouse"), "screen:\n{screen}");
}

/// The score in the News title sits between the keys that move it, each on
/// its own plate, and a click on a plate moves it like the key: in the
/// News view and on the Split strip alike.
#[test]
fn the_score_stepper_moves_the_news_filter() {
    for view in [ui::ViewId::News, ui::ViewId::Split] {
        let (mut app, _cmds) = news_app(view);
        let start = app.news_min_score;
        draw(&mut app, 160, 40);
        let button = |app: &App, want: Button| {
            app.hits
                .buttons
                .iter()
                .find(|(_, b)| *b == want)
                .map(|(r, _)| *r)
                .unwrap_or_else(|| panic!("{view:?}: no {want:?} in {:?}", app.hits.buttons))
        };
        let up = button(&app, Button::Score(1));
        let down = button(&app, Button::Score(-1));
        assert!(down.x < up.x, "{view:?}: the lowering key comes first");
        assert!(click(&mut app, up.x + up.width / 2, up.y));
        assert_eq!(app.news_min_score, start + 1, "{view:?}");
        draw(&mut app, 160, 40);
        let down = button(&app, Button::Score(-1));
        assert!(click(&mut app, down.x + down.width / 2, down.y));
        assert!(click(&mut app, down.x + down.width / 2, down.y));
        assert_eq!(app.news_min_score, start - 1, "{view:?}");
    }
}

/// Trending has no score, so no stepper and nothing to click.
#[test]
fn trending_has_no_stepper() {
    let (mut app, _cmds) = news_app(ui::ViewId::News);
    app.news_scope = crate::app::NewsScope::Trending;
    draw(&mut app, 160, 40);
    assert!(
        !app.hits
            .buttons
            .iter()
            .any(|(_, b)| matches!(b, Button::Score(_))),
        "{:?}",
        app.hits.buttons
    );
}

/// The screen row of a Settings row and the column of its value.
fn setting(app: &App, screen: &str, want: impl Fn(&SettingsRow) -> bool) -> (usize, u16, u16) {
    let row = settings_rows().iter().position(want).unwrap();
    let (area, _) = app
        .hits
        .settings
        .iter()
        .find(|(_, hit)| hit.0 == row)
        .unwrap_or_else(|| panic!("row {row} is not on screen:\n{screen}"));
    // Marker and label ahead of it.
    (row, area.x + 19, area.y)
}

#[test]
fn settings_rows_take_the_cursor_and_choices_step_both_ways() {
    let mut app = fake_app();
    app.open_settings();
    let screen = render_sized(&mut app, 100, 50);
    let is_theme = |r: &SettingsRow| matches!(r, SettingsRow::ThemeChoice);
    let (row, x, y) = setting(&app, &screen, is_theme);
    let line = screen.lines().nth(y.into()).unwrap();
    assert!(line.contains("Theme"), "{line}");
    let at: String = line.chars().skip(x.into()).take(2).collect();
    assert_eq!(at, "‹ ", "{line}");

    // The label only takes the cursor.
    let start = app.settings.theme_choice;
    assert!(click(&mut app, x - 10, y));
    assert_eq!(
        (app.settings.cursor, app.settings.theme_choice),
        (row, start)
    );
    // The left arrow steps back, the value and the right arrow forward.
    let presets = |dir| crate::theme::step_preset(start, dir);
    assert!(click(&mut app, x, y));
    assert_eq!(app.settings.theme_choice, presets(-1));
    render_sized(&mut app, 100, 50);
    assert!(click(&mut app, x + 3, y));
    assert_eq!(app.settings.theme_choice, start);
    let screen = render_sized(&mut app, 100, 50);
    let line = screen.lines().nth(y.into()).unwrap();
    let right = line.chars().position(|c| c == '›').unwrap() as u16;
    assert!(click(&mut app, right, y));
    assert_eq!(app.settings.theme_choice, presets(1));
    // The hint beside the value is not the value.
    let screen = render_sized(&mut app, 100, 50);
    let line = screen.lines().nth(y.into()).unwrap();
    let hint = line.split("color preset").next().unwrap().chars().count() as u16;
    assert!(click(&mut app, hint, y));
    assert_eq!(app.settings.theme_choice, presets(1));
    assert!(app.settings.open);
}

#[test]
fn a_click_edits_a_settings_field_and_another_click_keeps_the_text() {
    let mut app = fake_app();
    app.open_settings();
    let screen = render_sized(&mut app, 100, 50);
    let (every, x, y) = setting(&app, &screen, |r| matches!(r, SettingsRow::PollEvery));
    assert!(click(&mut app, x, y));
    assert!(app.settings.editing && app.settings.cursor == every);
    press(&mut app, KeyCode::Char('7'));
    assert_eq!(app.settings.input, "157");

    // Focusing the terminal, or aiming at the field again, drops nothing.
    let screen = render_sized(&mut app, 100, 50);
    assert!(!click(&mut app, 0, 0));
    assert!(!click(&mut app, x, y));
    assert!(app.settings.open && app.settings.editing);
    assert_eq!(app.settings.input, "157");

    // Another field: this one is kept as Enter keeps it, that one opens.
    let is_key = |r: &SettingsRow| matches!(r, SettingsRow::Key(f) if f.config_name == "finnhub");
    let (key, x, y) = setting(&app, &screen, is_key);
    assert!(click(&mut app, x, y));
    assert_eq!(app.settings.every_input, "157");
    assert!(app.settings.editing && app.settings.cursor == key);
    press(&mut app, KeyCode::Char('k'));
    let screen = render_sized(&mut app, 100, 50);
    // The hint line speaks for the field while it is open.
    assert!(click_hint(
        &mut app,
        Some(Modal::Settings),
        &screen,
        "enter apply"
    ));
    assert!(!app.settings.editing && app.settings.open);
    assert_eq!(app.settings.key_values["finnhub"], "k");
    let screen = render_sized(&mut app, 100, 50);
    assert!(click_hint(
        &mut app,
        Some(Modal::Settings),
        &screen,
        "esc close"
    ));
    assert!(!app.settings.open);
}

/// On 80x24 the box sheds its extras and scrolls with the cursor: a region
/// is the row really drawn there, and rows scrolled out have none.
#[test]
fn settings_regions_follow_a_short_scrolled_box() {
    let mut app = fake_app();
    app.open_settings();
    let last = settings_rows().len() - 1;
    let mut scrolled = false;
    for (cursor, height) in [(0, 24), (last, 24), (last, 14)] {
        app.settings.cursor = cursor;
        let screen = render_sized(&mut app, 80, height);
        let rows: Vec<usize> = app.hits.settings.iter().map(|(_, hit)| hit.0).collect();
        assert!(rows.contains(&cursor), "{screen}");
        scrolled |= !rows.contains(&0);
        for (area, (row, _)) in &app.hits.settings {
            let line = screen.lines().nth(area.y.into()).unwrap();
            let label = match settings_rows()[*row] {
                SettingsRow::Key(field) => field.label,
                SettingsRow::SourceChoice => "Source",
                SettingsRow::ExtendedSource => "Pre/after hours",
                SettingsRow::PollEvery => "Poll every",
                SettingsRow::NewsOpen => "Enter opens",
                SettingsRow::NewsLayout => "Layout",
                SettingsRow::CollapseNews => "Collapse news",
                SettingsRow::DefaultView => "Default view",
                SettingsRow::SummaryOpens => "Summary opens",
                SettingsRow::Borders => "Panels",
                SettingsRow::ThemeChoice => "Theme",
                SettingsRow::Candles => "Candles",
                SettingsRow::Animations => "Animations",
                SettingsRow::Mouse => "Mouse",
                SettingsRow::Save => "[ Save and close ]",
            };
            assert!(line.contains(label), "row {row} on {line}\n{screen}");
        }
    }
    assert!(scrolled, "the short box never scrolled");
}

#[test]
fn the_save_button_saves_and_the_frame_closes_without_it() {
    let dir = std::env::temp_dir().join(format!("alphai-tui-click-save-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("config.toml");
    for save in [false, true] {
        let mut app = fake_app();
        app.config_path = Some(path.clone());
        app.open_settings();
        app.settings.every_input = "42".into();
        app.settings.cursor = settings_rows().len() - 1;
        let screen = render_sized(&mut app, 80, 24);
        if save {
            let is_save = |r: &SettingsRow| matches!(r, SettingsRow::Save);
            let (_, x, y) = setting(&app, &screen, is_save);
            assert!(click(&mut app, x + 20, y), "beside the button");
            assert!(app.settings.open && !path.exists());
            assert!(click(&mut app, x - 10, y));
            assert_eq!(
                crate::config::load_from(&path).unwrap().unwrap().every,
                Some(42)
            );
        } else {
            assert!(click_hint(
                &mut app,
                Some(Modal::Settings),
                &screen,
                "esc close"
            ));
            assert!(!path.exists());
        }
        assert!(!app.settings.open);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn prompts_take_a_click_on_the_keys_they_name() {
    let prompt = Some(Modal::Prompt);
    for (width, height) in [(100, 30), (80, 24)] {
        let mut app = fake_app();
        press(&mut app, KeyCode::Char('a'));
        press(&mut app, KeyCode::Char('n'));
        let screen = render_sized(&mut app, width, height);
        assert!(click_hint(&mut app, prompt, &screen, "enter add"));
        assert!(!app.prompt.open);
        assert_eq!(app.symbols.last().unwrap(), "N");
        app.selected = 0;

        press(&mut app, KeyCode::Char('A'));
        let screen = render_sized(&mut app, width, height);
        press(&mut app, KeyCode::Char('>'));
        assert!(click_hint(&mut app, prompt, &screen, "ctrl-u, enter clear"));
        assert!(app.prompt.open && app.prompt.input.is_empty());
        for c in ">= 150".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        let screen = render_sized(&mut app, width, height);
        assert!(click_hint(&mut app, prompt, &screen, "enter arm"));
        assert!(!app.prompt.open && app.alerts.get("AAPL").is_some());

        press(&mut app, KeyCode::Char('A'));
        let screen = render_sized(&mut app, width, height);
        assert!(click_hint(&mut app, prompt, &screen, "esc cancel"));
        assert!(!app.prompt.open && app.alerts.get("AAPL").is_some());
    }
}

/// An emptied line is how a holding is forgotten, and that stays a key: the
/// same hint that saves a holding never deletes one.
#[test]
fn a_click_saves_a_holding_and_never_clears_one() {
    let mut app = fake_app();
    press(&mut app, KeyCode::Char('p'));
    for c in "10 150".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    let screen = render_sized(&mut app, 80, 24);
    // No config file to write to in a test: kept for the session, said so.
    click_hint(&mut app, Some(Modal::Prompt), &screen, "enter save");
    assert_eq!(app.positions.len(), 1);
    app.prompt = Default::default();

    press(&mut app, KeyCode::Char('p'));
    for input in ["", "0 150", "AAPL"] {
        app.prompt.input = input.into();
        let screen = render_sized(&mut app, 80, 24);
        assert!(click_hint(
            &mut app,
            Some(Modal::Prompt),
            &screen,
            "enter save"
        ));
        assert!(app.prompt.open, "{input:?}");
        assert_eq!(app.positions.len(), 1, "{input:?} cleared the holding");
        let screen = render_sized(&mut app, 80, 24);
        assert!(screen.contains("press Enter to clear"), "{screen}");
    }
    press(&mut app, KeyCode::Enter);
    assert!(app.positions.is_empty(), "the key still does");
}

#[test]
fn pickers_and_help_apply_and_cancel_by_click() {
    let (mut app, _cmds) = news_app(ui::ViewId::News);
    let all = app.news_categories;
    let on = Some(Modal::Categories);
    // Bare: no footer, so the box itself has to offer the way out.
    app.bare = true;
    for (text, applied) in [("esc cancel", false), ("enter apply", true)] {
        press(&mut app, KeyCode::Char('C'));
        let screen = render_sized(&mut app, 80, 24);
        assert!(click_hint(&mut app, on, &screen, "o only"));
        assert_eq!(app.category_picker.draft.shown(), 1);
        assert!(click_hint(&mut app, on, &screen, "space toggle"));
        assert!(click_hint(&mut app, on, &screen, "a all"));
        assert_eq!(app.category_picker.draft, all);
        assert!(click_hint(&mut app, on, &screen, "o only"));
        assert!(click_hint(&mut app, on, &screen, text));
        assert!(!app.category_picker.open);
        assert_eq!(app.news_categories != all, applied, "{text}");
    }

    let on = Some(Modal::TickerSearch);
    for (text, symbol) in [("esc cancel", "AAPL"), ("enter select", "MSFT")] {
        press(&mut app, KeyCode::Char('/'));
        for c in "msft".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        let screen = render_sized(&mut app, 80, 24);
        assert!(click_hint(&mut app, on, &screen, text));
        assert!(!app.ticker_search.open);
        assert_eq!(app.selected_symbol(), symbol);
    }

    press(&mut app, KeyCode::Char('?'));
    let screen = render_sized(&mut app, 80, 24);
    assert!(click_hint(
        &mut app,
        Some(Modal::Help),
        &screen,
        "esc close"
    ));
    assert!(!app.help.open);
}

/// The footer names an overlay's keys too, and its hints belong to that
/// overlay: they press nothing once it is gone, Esc least of all.
#[test]
fn footer_hints_act_on_the_open_overlay_only() {
    let (mut app, _cmds) = news_app(ui::ViewId::News);
    press(&mut app, KeyCode::Char('v'));
    let screen = render_sized(&mut app, 100, 30);
    let on = Some(Modal::Article);
    opened_urls();
    click_hint(&mut app, on, &screen, "⏎ open in browser");
    assert_eq!(opened_urls().len(), 1);
    // Closed from the keyboard before the next frame: the stale hint is
    // the overlay's, and there is no overlay.
    press(&mut app, KeyCode::Esc);
    assert!(!click_hint(&mut app, on, &screen, "esc/v close"));
    press(&mut app, KeyCode::Char('v'));
    let screen = render_sized(&mut app, 100, 30);
    assert!(click_hint(&mut app, on, &screen, "esc/v close"));
    assert!(!app.article_overlay.open);
}

/// The card's title opens what Enter opens and the line under it names both
/// pages, wherever the card is drawn. The long title wraps, and each row of
/// it is a link on the cells it really takes.
#[test]
fn a_card_links_its_pages_on_the_rows_they_are_drawn_on() {
    let alphai = "https://alphai.io/news/article/07-10/abc123/";
    // The pane beside the list, the card in place under the chart, and the
    // overlay on a small terminal.
    for (width, height, v, on) in [
        (160, 40, false, None),
        (160, 40, true, Some(Modal::Article)),
        (100, 30, true, Some(Modal::Article)),
        (80, 24, true, Some(Modal::Article)),
    ] {
        let context = format!("{width}x{height} v={v}");
        let mut app = linked_app(ui::ViewId::News);
        if v {
            press(&mut app, KeyCode::Char('v'));
        }
        let screen = render_sized(&mut app, width, height);
        let shown = links(&app, on, &screen);
        let title: Vec<&str> = shown
            .iter()
            .filter(|(text, _)| text != "alphai.io" && text != "example.com")
            .map(|(text, url)| {
                assert!(url.starts_with(alphai), "{context}: {url}");
                text.as_str()
            })
            .collect();
        assert!(title.len() > 1, "{context}: the title should wrap");
        let whole = &app.feeds["AAPL"].articles[0].original.title;
        assert_eq!(&title.join(" "), whole, "{context}\n{screen}");

        let opened = click_link(&mut app, on, &screen, title[1]);
        assert!(opened[0].starts_with(alphai), "{context}: {opened:?}");
        let opened = click_link(&mut app, on, &screen, "alphai.io");
        assert!(opened[0].starts_with(alphai), "{context}: {opened:?}");
        let opened = click_link(&mut app, on, &screen, "example.com");
        assert_eq!(opened, [ORIGINAL], "{context}");
        assert_eq!(app.article_overlay.open, v, "{context}: still reading");

        // The setting that sends Enter to the source moves the title only.
        app.config.news_open = Some("original".into());
        let screen = render_sized(&mut app, width, height);
        let row = links(&app, on, &screen)[0].0.clone();
        assert_eq!(click_link(&mut app, on, &screen, &row), [ORIGINAL]);
        let opened = click_link(&mut app, on, &screen, "alphai.io");
        assert!(opened[0].starts_with(alphai), "{context}: {opened:?}");
    }
}

#[test]
fn card_links_scroll_with_the_card_and_out_of_it() {
    let mut app = linked_app(ui::ViewId::News);
    press(&mut app, KeyCode::Char('v'));
    let on = Some(Modal::Article);
    let screen = render_sized(&mut app, 80, 24);
    let rows = links(&app, on, &screen);
    let (first, second) = (rows[0].0.clone(), rows[1].0.clone());
    assert_eq!(rows.len(), 5, "three rows of title, two pages: {rows:?}");

    press(&mut app, KeyCode::Down);
    let screen = render_sized(&mut app, 80, 24);
    assert_eq!(app.article_overlay.scroll, 1);
    let rows = links(&app, on, &screen);
    assert_eq!(rows[0].0, second, "the first row left with its link");
    assert_eq!(rows.len(), 4, "{rows:?}");
    for _ in 0..3 {
        press(&mut app, KeyCode::Down);
    }
    let screen = render_sized(&mut app, 80, 24);
    assert_eq!(app.article_overlay.scroll, 4);
    assert!(!screen.contains(&first), "{screen}");
    assert_eq!(links(&app, on, &screen), [], "{screen}");
    // The article stays open, and what is on those cells now is text.
    let (modal, _) = app.hits.modal.unwrap();
    opened_urls();
    for y in modal.y + 1..modal.bottom() - 1 {
        assert!(!click(&mut app, modal.x + 3, y));
    }
    assert!(opened_urls().is_empty() && app.article_overlay.open);
}

/// Insider filings go to the filing itself, and the narrow pane under the
/// list has the same links as the column beside it.
#[test]
fn filing_cards_link_the_filing() {
    for (width, height) in [(80, 24), (160, 40)] {
        let mut app = fake_app();
        app.view_idx = ui::view_index(ui::ViewId::Insider);
        let mut a = filing("Officer sold 10,000 shares", "direct");
        a.original.uid = "f4".into();
        let bundle = FeedBundle::new(vec![a], None, None);
        app.feeds.insert(alphai::insider_key("AAPL"), bundle);
        let screen = render_sized(&mut app, width, height);
        let filing = ["https://example.com/f?utm_source=alphai-tui"];
        for text in ["Officer sold 10,000 shares", "sec.gov"] {
            assert_eq!(click_link(&mut app, None, &screen, text), filing);
        }
        let opened = click_link(&mut app, None, &screen, "alphai.io");
        assert!(opened[0].contains("alphai.io/news/article/07-10/f4/"));
    }
}

/// An overlay covers the card behind it: its links must not open through
/// the box, nor answer before the first frame with the overlay on it.
#[test]
fn no_link_opens_from_under_an_overlay() {
    for key in ['?', 's', 'a', 'C', '/'] {
        let mut app = linked_app(ui::ViewId::News);
        let screen = render_sized(&mut app, 160, 40);
        let behind: Vec<_> = app.hits.links.iter().map(|l| l.area).collect();
        let behind_urls: Vec<_> = app.hits.links.iter().map(|l| l.target.clone()).collect();
        assert!(!links(&app, None, &screen).is_empty());
        press(&mut app, KeyCode::Char(key));
        for drawn in [false, true] {
            if drawn {
                render_sized(&mut app, 160, 40);
            }
            opened_urls();
            for area in &behind {
                // Help closes on a click outside it; the next one is not
                // under an overlay any more.
                app.help.open = key == '?';
                click(&mut app, area.x, area.y);
                // The box may name a page of its own there; the card's is
                // what must not come through.
                let through = opened_urls().iter().any(|url| behind_urls.contains(url));
                assert!(!through, "{key} drawn={drawn}");
            }
        }
    }
}

/// Where the app says a key is to be had, the page is a click away: in the
/// gate of every view that needs one, whatever its width does to centering,
/// in the key prompt, and in Settings.
#[test]
fn the_page_that_gives_out_keys_is_a_link() {
    let site = ["https://alphai.io?utm_source=alphai-tui"];
    for (width, height) in [(80, 24), (81, 24), (121, 30), (31, 12)] {
        for view in [ui::ViewId::News, ui::ViewId::Radar, ui::ViewId::Split] {
            let mut app = fake_app();
            app.alphai_enabled = false;
            app.view_idx = ui::view_index(view);
            let screen = render_sized(&mut app, width, height);
            if view == ui::ViewId::Split && !screen.contains("alphai.io") {
                continue; // No room for the strip.
            }
            assert_eq!(click_link(&mut app, None, &screen, "alphai.io"), site);
            press(&mut app, KeyCode::Enter);
            assert!(app.prompt.open);
            if width < 58 {
                continue;
            }
            let screen = render_sized(&mut app, width, height);
            let prompt = Some(Modal::Prompt);
            assert_eq!(click_link(&mut app, prompt, &screen, "alphai.io"), site);
            assert!(app.prompt.open, "the prompt waits for the key");
        }
    }

    let mut app = fake_app();
    app.config.keys.clear();
    app.open_settings();
    let settings = Some(Modal::Settings);
    let screen = render_sized(&mut app, 100, 50);
    if std::env::var("ALPHAI_API_KEY").is_err() {
        let opened = click_link(&mut app, settings, &screen, "alphai.io/developers");
        assert_eq!(
            opened,
            ["https://alphai.io/developers?utm_source=alphai-tui"]
        );
        assert!(!app.settings.editing, "the page, not the field");
    }
    // The other sources say where their keys come from too.
    app.settings.cursor = settings_rows()
        .iter()
        .position(|r| matches!(r, SettingsRow::Key(f) if f.config_name == "finnhub"))
        .unwrap();
    let screen = render_sized(&mut app, 100, 50);
    let opened = click_link(&mut app, settings, &screen, "finnhub.io");
    assert_eq!(opened, ["https://finnhub.io?utm_source=alphai-tui"]);
}

/// The keys the panes name in their titles and lines work like the keys.
#[test]
fn keys_named_beside_a_card_press() {
    let mut app = linked_app(ui::ViewId::News);
    let screen = render_sized(&mut app, 160, 40);
    assert!(click_hint(&mut app, None, &screen, " v  expand"));
    assert!(app.article_overlay.open);
    let screen = render_sized(&mut app, 160, 40);
    let on = Some(Modal::Article);
    opened_urls();
    assert!(click_hint(&mut app, on, &screen, " ⏎  open"));
    assert_eq!(opened_urls().len(), 1);
    assert!(click_hint(&mut app, on, &screen, " v  back"));
    assert!(!app.article_overlay.open);

    // The line over the market feed names the scope after it.
    app.news_scope = crate::app::NewsScope::Trending;
    let bundle = FeedBundle::new(vec![market_article("Market news", 3)], None, None);
    app.feeds.insert(TRENDING_KEY.into(), bundle);
    let screen = render_sized(&mut app, 160, 40);
    assert!(click_hint(&mut app, None, &screen, "f: back to AAPL"));
    assert_eq!(app.news_scope, crate::app::NewsScope::Ticker);

    // A failed feed offers the retry under an error of any length.
    let error = "the request timed out after a long wait and ".repeat(4);
    app.feeds.clear();
    app.alphai_errors.insert("AAPL".into(), error);
    let screen = render_sized(&mut app, 80, 24);
    assert!(click_hint(&mut app, None, &screen, "press r to retry"));
}

/// An earnings filing's card points at the full read, below paragraphs that
/// wrap: a click there is the view's digit, and only where the digit works.
#[test]
fn the_pointer_to_the_full_read_opens_it() {
    let mut app = linked_app(ui::ViewId::News);
    let a = &mut app.feeds.get_mut("AAPL").unwrap().articles[0];
    a.original.source_domain = "sec.gov".into();
    a.original.summary = "A long summary that has to wrap in the pane. ".repeat(5);
    let screen = render_sized(&mut app, 160, 40);
    assert!(click_hint(
        &mut app,
        None,
        &screen,
        "Earnings read · press 6"
    ));
    assert_eq!(app.view_id(), ui::ViewId::Earnings);

    app.view_idx = ui::view_index(ui::ViewId::News);
    press(&mut app, KeyCode::Char('v'));
    let screen = render_sized(&mut app, 100, 40);
    assert!(screen.contains("press 6"), "{screen}");
    let keys = &app.hits.keys;
    assert!(
        keys.iter()
            .all(|k| !under(&screen, k.area).contains("press 6"))
    );
}

/// The hint under the list loads the next page, once: the request is the
/// reader's own, unlike a page a trackpad flick would fetch.
#[test]
fn a_click_on_load_older_asks_for_one_page() {
    let (mut app, mut cmds) = news_app(ui::ViewId::News);
    let screen = render_sized(&mut app, 160, 40);
    while cmds.try_recv().is_ok() {}
    assert!(click_hint(&mut app, None, &screen, "↓ load older articles"));
    assert_eq!(app.news_selected, 2, "from the last row, like the key");
    assert!(matches!(cmds.try_recv(), Ok(alphai::Cmd::FetchNews {
        cursor: Some(c), ..
    }) if c == "cur1"));
    assert!(click_hint(&mut app, None, &screen, "↓ load older articles"));
    assert!(cmds.try_recv().is_err(), "one page in flight is enough");
}

/// One rule in every list: the first click selects, a second one on the
/// same row does what v or Enter does there.
#[test]
fn a_second_click_does_what_the_row_keys_do() {
    let at = |app: &App, kind: ListKind, row: u16| {
        let area = list(app, kind).area;
        (area.x + 4, area.y + row)
    };
    // Radar: Enter, into the ticker's own news.
    let (mut app, _cmds) = super::radar::radar_app();
    draw(&mut app, 137, 37);
    // The reading opens on the watched ticker; any other row is a first
    // click.
    let other = u16::from(app.radar_row() == Some(0));
    let (x, y) = at(&app, ListKind::Radar, other);
    assert!(click(&mut app, x, y));
    assert_eq!(app.view_id(), ui::ViewId::Radar, "the first only selects");
    assert_eq!(app.radar_row(), Some(usize::from(other)));
    let ticker = app.focused_symbol();
    assert!(click(&mut app, x, y));
    assert_eq!(app.view_id(), ui::ViewId::News);
    assert_eq!(app.selected_symbol(), ticker);

    // People: Enter, the person's latest filing.
    let (mut app, _cmds) = super::insider::crwv_app();
    press(&mut app, KeyCode::Char('x'));
    draw(&mut app, 185, 42);
    let (x, y) = at(&app, ListKind::People, 1);
    opened_urls();
    assert!(click(&mut app, x, y));
    assert_eq!((app.insider_person, opened_urls().len()), (1, 0));
    press(&mut app, KeyCode::Enter);
    let by_key = opened_urls();
    assert!(click(&mut app, x, y));
    assert_eq!(opened_urls(), by_key);
    assert_eq!(by_key.len(), 1);
    assert_eq!(app.insider_person, 1);

    // Insider filings: v, which shows and hides the card column where there
    // is one and opens the card over the screen where there is not.
    press(&mut app, KeyCode::Char('x'));
    draw(&mut app, 185, 42);
    let (x, y) = at(&app, ListKind::Feed, 2);
    let column = app.insider_card;
    assert!(click(&mut app, x, y));
    assert_eq!((app.news_selected, app.insider_card), (2, column));
    assert!(click(&mut app, x, y));
    assert_eq!(app.insider_card, !column);
    assert!(!app.article_overlay.open);
    draw(&mut app, 80, 30);
    let (x, y) = at(&app, ListKind::Feed, 1);
    click(&mut app, x, y);
    assert!(!app.article_overlay.open);
    click(&mut app, x, y);
    assert!(app.article_overlay.open);

    // Calendar: v, the event's card.
    let (mut app, _cmds) = super::calendar::fixture();
    super::calendar::pick(&mut app, "HUM");
    draw(&mut app, 110, 32);
    let rows = &app.hits.calendar_rows;
    let last = rows.iter().rposition(Option::is_some).unwrap() as u16;
    let (x, y) = at(&app, ListKind::Calendar, last);
    assert!(click(&mut app, x, y));
    assert!(app.calendar_overlay.is_none());
    draw(&mut app, 110, 32);
    assert!(click(&mut app, x, y));
    assert!(app.calendar_overlay.is_some());

    // Portfolio: neither key does anything there, so nothing opens.
    let mut app = held_app();
    app.view_idx = ui::view_index(ui::ViewId::Portfolio);
    draw(&mut app, 120, 24);
    let (x, y) = at(&app, ListKind::Portfolio, 1);
    for _ in 0..2 {
        click(&mut app, x, y);
        assert_eq!(app.portfolio_selected, 1);
        assert!(!app.prompt.open && app.view_id() == ui::ViewId::Portfolio);
    }
    assert_eq!(app.positions.len(), 2);
}

/// A macro event names its source, and a report where Enter takes it: in
/// the block under the table and on the card, on the rows they are on.
#[test]
fn calendar_events_link_their_source() {
    let source = "https://example.com/release";
    let (mut app, _cmds) = super::calendar::fixture();
    let rows = ui::calendar::agenda(&app, app.now());
    let cpi = rows.iter().position(|r| r.title == "CPI").unwrap();
    app.choose_calendar_row(&rows, cpi);
    let screen = render_sized(&mut app, 110, 32);
    for text in ["CPI", "example.com"] {
        assert_eq!(click_link(&mut app, None, &screen, text), [source]);
    }
    press(&mut app, KeyCode::Char('v'));
    let on = Some(Modal::Calendar);
    for (width, height) in [(110, 32), (80, 24), (44, 20)] {
        let screen = render_sized(&mut app, width, height);
        for text in ["CPI", "example.com"] {
            assert_eq!(click_link(&mut app, on, &screen, text), [source]);
        }
        assert!(app.calendar_overlay.is_some());
    }
    // Bare: the frame of the card offers the way out the footer would.
    app.bare = true;
    let screen = render_sized(&mut app, 80, 24);
    assert!(click_hint(&mut app, on, &screen, "esc close"));
    app.bare = false;

    super::calendar::pick(&mut app, "NVDA");
    let screen = render_sized(&mut app, 110, 32);
    assert!(click_hint(&mut app, None, &screen, "v more"));
    let screen = render_sized(&mut app, 110, 32);
    assert!(click_hint(&mut app, on, &screen, "⏎ open"));
    assert_eq!(app.view_id(), ui::ViewId::Earnings);
    assert_eq!(app.earnings_symbol(), "NVDA");

    let (mut app, _cmds) = super::calendar::fixture();
    let error = "the request timed out".to_string();
    app.alphai_errors.insert(alphai::CALENDAR_KEY.into(), error);
    let screen = render_sized(&mut app, 110, 32);
    assert!(click_hint(&mut app, None, &screen, "r to retry"));
}

/// The headline of the read opens its page, and so does the site's name on
/// the frame, which stays when the headline scrolls away. Older reads below
/// it link pages of their own.
#[test]
fn the_earnings_read_links_its_page_through_the_scroll() {
    let (mut app, _cmds) = earnings_app(FULL_METRICS, "2026-11-17");
    let data = &mut app.earnings.get_mut("NVDA").unwrap().data;
    let mut older = data.reports[0].clone();
    older.uid = "earn0".into();
    data.reports.push(older);
    opened_urls();
    press(&mut app, KeyCode::Enter);
    let by_key = opened_urls();
    assert!(by_key[0].contains("/earn1/"), "{by_key:?}");

    let headline = "NVDA announces second quarter results";
    let screen = render_sized(&mut app, 80, 24);
    assert_eq!(click_link(&mut app, None, &screen, headline), by_key);
    assert_eq!(click_link(&mut app, None, &screen, "alphai.io"), by_key);

    app.earnings_scroll = u16::MAX;
    let screen = render_sized(&mut app, 80, 24);
    assert!(app.earnings_scroll > 2, "the read should not fit");
    let shown = links(&app, None, &screen);
    assert!(
        shown.iter().all(|(text, _)| text == "alphai.io"),
        "{shown:?}"
    );
    let older: Vec<bool> = shown.iter().map(|l| l.1.contains("/earn0/")).collect();
    assert_eq!(older, [true, false], "the older read, then the frame");
}

/// A story behind the reading opens where the News view would take it, its
/// outlet the original; a filing opens at the SEC.
#[test]
fn radar_stories_and_filings_are_links() {
    for (width, height) in [(137, 37), (80, 30)] {
        let (mut app, _cmds) = super::radar::radar_app();
        app.radar_ticker = Some("TSLA".into());
        let screen = render_sized(&mut app, width, height);
        let title = "Tesla, Inc. sample headline 2";
        let original = "https://example.com/tsla/1?utm_source=alphai-tui";
        let opened = click_link(&mut app, None, &screen, title);
        assert!(
            opened[0].starts_with("https://alphai.io/news/article/12-25/tsla1/"),
            "{opened:?}"
        );
        let outlets: Vec<_> = links(&app, None, &screen)
            .into_iter()
            .filter(|(text, _)| text == "example.com")
            .collect();
        assert_eq!(outlets.len(), 3, "{screen}");
        assert_eq!(outlets[1].1, original);
        app.config.news_open = Some("original".into());
        let screen = render_sized(&mut app, width, height);
        assert_eq!(click_link(&mut app, None, &screen, title), [original]);
        if width > 100 {
            let filing = "Tesla files a sample 8-K";
            let opened = click_link(&mut app, None, &screen, filing);
            assert_eq!(opened, ["https://www.sec.gov/?utm_source=alphai-tui"]);
        }
        assert_eq!(app.view_id(), ui::ViewId::Radar);
    }
}
