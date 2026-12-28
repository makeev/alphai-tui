//! The Split desk: the chart, the news column and the ticker cards, what a
//! click on each of them does, and what the layout costs in requests.

use super::overview::{LIST, arrive, overview_app, reading, sent};
use super::*;
use crate::app::SplitLayout;
use crate::ui::hits::{ListKind, Scroll};
use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

fn desk_app(symbols: &[&str]) -> (App, tokio::sync::mpsc::UnboundedReceiver<alphai::Cmd>) {
    let (mut app, cmds) = overview_app(symbols);
    app.split_layout = SplitLayout::Desk;
    (app, cmds)
}

/// Three stories of the first ticker, the second one the radar's lead.
fn with_news(app: &mut App, symbol: &str, lead: &str) {
    let long = "A supplier walks away from the largest contract it ever had and says why";
    app.feeds.insert(
        symbol.into(),
        FeedBundle::new(
            vec![
                article(long, symbol, 9, "negative"),
                article(lead, symbol, 5, "positive"),
                article("Buyback extended", symbol, 7, "positive"),
            ],
            None,
            None,
        ),
    );
}

pub(super) fn mouse(app: &mut App, kind: MouseEventKind, x: u16, y: u16) -> bool {
    app.handle_mouse(MouseEvent {
        kind,
        column: x,
        row: y,
        modifiers: KeyModifiers::NONE,
    })
}

pub(super) fn click(app: &mut App, x: u16, y: u16) -> bool {
    mouse(app, MouseEventKind::Down(MouseButton::Left), x, y)
}

/// Where `text` starts on the screen, by character cells.
pub(super) fn find(screen: &str, text: &str) -> (u16, u16) {
    screen
        .lines()
        .enumerate()
        .find_map(|(y, l)| {
            let at = l.find(text)?;
            Some((l[..at].chars().count() as u16, y as u16))
        })
        .unwrap_or_else(|| panic!("no {text:?}:\n{screen}"))
}

#[test]
fn every_ticker_has_its_lead_story_under_its_price() {
    let (mut app, _cmds) = desk_app(&LIST);
    arrive(&mut app, reading());
    with_news(&mut app, "TSLA", "Something else");
    let screen = render_sized(&mut app, 200, 60);
    let (chart, _) = find(&screen, "TSLA ·");
    let (news, _) = find(&screen, " News ");
    let (list, _) = find(&screen, "Watchlist · 10");
    assert!(chart < news && news < list, "{screen}");
    let column: Vec<String> = screen
        .lines()
        .skip(4)
        .map(|l| l.chars().skip(usize::from(list)).collect())
        .collect();
    for r in &reading().results {
        let Some(lead) = r.lead() else { continue };
        if !LIST.contains(&r.ticker.as_str()) {
            continue;
        }
        let at = column
            .iter()
            .position(|l| l.trim_start_matches(['│', '▌', ' ']).starts_with(&r.ticker))
            .unwrap_or_else(|| panic!("no card for {}:\n{screen}", r.ticker));
        // Long titles wrap: the first words are enough to tell the story.
        let start: String = lead.title.chars().take(12).collect();
        assert!(
            column[at + 1..at + 5]
                .iter()
                .any(|l| l.contains(start.trim())),
            "{} has no story under it:\n{screen}",
            r.ticker
        );
    }
    assert!(!screen.contains("News/usual"), "{screen}");
}

/// `find`, in the column that starts at `from`.
fn find_from(screen: &str, text: &str, from: u16) -> (u16, u16) {
    let column: String = screen
        .lines()
        .map(|l| l.chars().skip(usize::from(from)).collect::<String>() + "\n")
        .collect();
    let (x, y) = find(&column, text);
    (x + from, y)
}

#[test]
fn a_short_watchlist_opens_the_top_story_under_it() {
    let (mut app, mut cmds) = desk_app(&["TSLA", "AAPL"]);
    let lead = reading().results[0].lead().unwrap().title.clone();
    with_news(&mut app, "TSLA", &lead);
    // Without a reading the best scored story stands in for the lead one.
    let screen = render_sized(&mut app, 200, 60);
    let (x, y) = find(&screen, "TSLA · top story");
    assert!(find_from(&screen, "A supplier", x).1 > y, "{screen}");

    arrive(&mut app, reading());
    let screen = render_sized(&mut app, 200, 60);
    let (x, y) = find(&screen, "TSLA · top story");
    let column: Vec<String> = screen
        .lines()
        .skip(usize::from(y))
        .map(|l| l.chars().skip(usize::from(x)).collect())
        .collect();
    assert!(column.iter().any(|l| l.contains(&lead)), "{screen}");
    assert!(!column.iter().any(|l| l.contains("A supplier")), "{screen}");

    // The wheel belongs to the story there and a click opens it.
    let (pane, _) = *app
        .hits
        .scrolls
        .iter()
        .find(|(_, s)| *s == Scroll::TopStory)
        .expect("the story pane takes the wheel");
    while cmds.try_recv().is_ok() {}
    let selected = app.selected;
    mouse(&mut app, MouseEventKind::ScrollDown, pane.x + 3, pane.y + 2);
    assert_eq!(app.selected, selected, "the wheel moved the watchlist");
    // Its title is a link, the text under it leads to its row in the news.
    crate::app::opened_urls();
    click(&mut app, pane.x + 3, pane.y + 1);
    assert_eq!(crate::app::opened_urls().len(), 1);
    assert_eq!(app.view_id(), ui::ViewId::Split);
    assert!(click(&mut app, pane.x + 3, pane.y + 4));
    assert_eq!(app.view_id(), ui::ViewId::Split);
    assert!(app.split_news);
    assert_eq!(app.news_selected, 1);
    assert!(cmds.try_recv().is_err(), "a click requested a feed");

    // Ten tickers need the room themselves.
    let (mut app, _cmds) = desk_app(&LIST);
    arrive(&mut app, reading());
    with_news(&mut app, "TSLA", &lead);
    let screen = render_sized(&mut app, 200, 45);
    assert!(!screen.contains("top story"), "{screen}");
}

#[test]
fn a_card_selects_and_so_does_any_line_of_a_headline() {
    let (mut app, mut cmds) = desk_app(&["TSLA", "AAPL", "NVDA"]);
    arrive(&mut app, reading());
    with_news(&mut app, "TSLA", "Shares slip");
    let screen = render_sized(&mut app, 160, 45);
    while cmds.try_recv().is_ok() {}

    // The second line of the wrapped headline, not the one it starts on.
    let (x, y) = find(&screen, "A supplier");
    assert!(click(&mut app, x, y + 1));
    assert_eq!((app.view_id(), app.news_selected), (ui::ViewId::Split, 0));
    assert!(app.split_news && !app.desk_card);
    render_sized(&mut app, 160, 45);
    assert!(click(&mut app, x, y + 1), "the second click opens the card");
    assert!(app.desk_card);
    press(&mut app, KeyCode::Right);
    render_sized(&mut app, 160, 45);
    let rows: Vec<usize> = app
        .hits
        .lists
        .iter()
        .filter(|l| l.kind == ListKind::NewsStrip && l.area.height == 1 && l.area.x == x - 1)
        .map(|l| l.first)
        .collect();
    assert!(rows.is_sorted() && rows.contains(&2), "{rows:?}");

    let (card, idx) = app.hits.cards[2];
    assert_eq!(idx, 2);
    assert!(click(&mut app, card.x + 3, card.y + card.height - 1));
    assert_eq!(app.selected_symbol(), "NVDA");
    assert!(mouse(
        &mut app,
        MouseEventKind::ScrollUp,
        card.x + 3,
        card.y
    ));
    assert_eq!(app.selected_symbol(), "AAPL");
}

/// One request for the whole list, one for the feed on the screen and one
/// more for a ticker the cursor rests on, like the overview. Only a long
/// list on a short terminal differs: the overview has no room for a feed
/// there and stops loading them, the desk still shows one.
#[test]
fn the_desk_costs_one_request_and_the_feeds_it_shows() {
    let names: Vec<String> = (0..14).map(|i| format!("T{i}")).collect();
    let long: Vec<&str> = names.iter().map(String::as_str).collect();
    // What the start costs, and then a step down the list.
    let cost = |layout, symbols: &[&str], height| {
        let (mut app, mut cmds) = overview_app(symbols);
        app.split_layout = layout;
        // The event loop's order: ask, then draw.
        for _ in 0..3 {
            app.ensure_alphai_data();
            render_sized(&mut app, 160, height);
        }
        let start = sent(&mut cmds);
        press(&mut app, KeyCode::Down);
        let rested = std::time::Instant::now() + std::time::Duration::from_secs(1);
        app.ensure_alphai_data_at(app.now(), rested);
        (start, sent(&mut cmds))
    };
    for (symbols, height, step) in [
        (&LIST[..], 60, (0, 1)),
        (&LIST[..3], 24, (0, 1)),
        (&long[..], 60, (0, 1)),
        (&long[..], 24, (0, 0)),
    ] {
        let case = format!("{} tickers, {height} rows", symbols.len());
        let overview = cost(SplitLayout::Overview, symbols, height);
        assert_eq!(overview, ((1, 1), step), "{case}");
        let desk = cost(SplitLayout::Desk, symbols, height);
        assert_eq!(desk, ((1, 1), (0, 1)), "{case}");
    }
}

#[test]
fn a_narrow_or_low_terminal_gets_the_overview() {
    let (mut app, _cmds) = desk_app(&["TSLA", "AAPL"]);
    arrive(&mut app, reading());
    for (width, height, desk) in [
        (119, 45, false),
        (120, 45, true),
        (160, 22, false),
        (160, 23, true),
    ] {
        let screen = render_sized(&mut app, width, height);
        assert_eq!(
            screen.contains("News/usual"),
            !desk,
            "{width}x{height}:\n{screen}"
        );
    }
}

/// Any list on any screen: the selected card is on it, and no card runs
/// into the frame or the next one.
#[test]
fn the_selected_card_is_always_on_the_screen() {
    let names: Vec<String> = (0..120).map(|i| format!("T{i}")).collect();
    for keyed in [true, false] {
        for count in [1, 4, 30, 120] {
            let mut symbols: Vec<&str> = LIST.into_iter().take(count).collect();
            symbols.extend(names.iter().map(String::as_str).take(count - symbols.len()));
            let (mut app, _cmds) = desk_app(&symbols);
            app.alphai_enabled = keyed;
            if keyed {
                arrive(&mut app, reading());
                with_news(&mut app, "TSLA", "Shares slip");
            }
            for (width, height) in [(80, 24), (120, 24), (137, 34), (160, 45), (300, 80)] {
                for cursor in [0, count / 2, count - 1] {
                    app.selected = cursor;
                    render_sized(&mut app, width, height);
                    if width < 120 {
                        continue;
                    }
                    let cards = &app.hits.cards;
                    let at = format!("{count} tickers, {width}x{height}, cursor {cursor}");
                    assert!(cards.iter().any(|(_, i)| *i == cursor), "{at}");
                    assert!(
                        cards.windows(2).all(|w| w[0].0.bottom() <= w[1].0.y),
                        "{at}: {cards:?}"
                    );
                    assert!(cards.iter().all(|(r, _)| r.bottom() < height), "{at}");
                    // A flick each way over everything that scrolls, and
                    // the same offsets on the next, smaller or larger, size.
                    for (pane, _) in app.hits.scrolls.clone() {
                        for kind in [MouseEventKind::ScrollUp, MouseEventKind::ScrollDown] {
                            for _ in 0..7 {
                                mouse(&mut app, kind, pane.x + 1, pane.y + 1);
                            }
                            render_sized(&mut app, width, height);
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn without_a_key_the_cards_are_prices_and_the_news_says_how_to_connect() {
    let (mut app, mut cmds) = desk_app(&["TSLA", "AAPL"]);
    app.alphai_enabled = false;
    let screen = render_sized(&mut app, 160, 45);
    assert!(screen.contains("101.00"), "{screen}");
    assert!(!screen.contains("no news found"), "{screen}");
    assert!(!screen.contains("top story"), "{screen}");
    assert!(screen.to_lowercase().contains("connect"), "{screen}");
    assert_eq!(sent(&mut cmds), (0, 0));
}

/// The terminal's own colors have no selection color to put under a card,
/// and an inverted line would leave the figures as colored patches.
#[test]
fn only_the_ticker_is_inverted_on_the_terminals_own_colors() {
    let (mut app, _cmds) = desk_app(&["TSLA", "AAPL"]);
    arrive(&mut app, reading());
    let mut terminal = Terminal::new(TestBackend::new(160, 45)).unwrap();
    terminal.draw(|f| ui::draw(f, &mut app)).unwrap();
    let buf = terminal.backend().buffer();
    let (card, _) = app.hits.cards[0];
    let inverted: String = card
        .positions()
        .filter(|p| {
            buf[*p]
                .modifier
                .contains(ratatui::style::Modifier::REVERSED)
        })
        .map(|p| buf[p].symbol())
        .collect();
    assert_eq!(inverted, "TSLA");
}

/// Without the arrows on it the strip has no cursor: the wheel moves the
/// stories themselves, stops at both ends and starts over for another ticker.
#[test]
fn the_wheel_walks_the_news_to_the_last_story() {
    for layout in [SplitLayout::Desk, SplitLayout::Overview] {
        let (mut app, mut cmds) = desk_app(&LIST);
        app.split_layout = layout;
        arrive(&mut app, reading());
        for symbol in ["TSLA", "AAPL"] {
            let stories = (0..40)
                .map(|i| article(&format!("Story number {i}."), symbol, 7, "positive"))
                .collect();
            app.feeds
                .insert(symbol.into(), FeedBundle::new(stories, None, None));
        }
        let screen = render_sized(&mut app, 160, 45);
        while cmds.try_recv().is_ok() {}
        let (x, y) = find(&screen, "Story number 0.");
        assert!(!mouse(&mut app, MouseEventKind::ScrollUp, x, y));
        assert!(!screen.contains("Story number 39."), "{screen}");
        let mut turns = 0;
        let mut last = screen;
        while mouse(&mut app, MouseEventKind::ScrollDown, x, y) {
            last = render_sized(&mut app, 160, 45);
            turns += 1;
            assert!(turns < 40, "the wheel never reaches an end");
        }
        assert!(last.contains("Story number 39."), "{last}");
        assert!(cmds.try_recv().is_err(), "the wheel paged the feed");

        // A click names the story under the pointer, not the first ones.
        let (x, y) = find(&last, "Story number 39.");
        assert!(click(&mut app, x, y));
        assert_eq!(app.news_selected, 39);

        press(&mut app, KeyCode::Esc);
        app.selected = 1;
        let screen = render_sized(&mut app, 160, 45);
        assert!(screen.contains("Story number 0."), "{screen}");
    }
}

/// The wheel turns what the pointer is over, rows that hold no text
/// included: the end of a page can leave some under the last story, and a
/// reader stuck there could not go back.
#[test]
fn no_row_of_the_desk_ignores_the_wheel() {
    let names: Vec<String> = (0..30).map(|i| format!("T{i}")).collect();
    let symbols: Vec<&str> = names.iter().map(String::as_str).collect();
    for (width, height) in [(160, 45), (130, 24)] {
        let (mut app, _cmds) = desk_app(&symbols);
        let stories = (0..40)
            .map(|i| {
                let words = "word ".repeat(i % 7 * 5);
                article(&format!("Story number {i}. {words}"), "T0", 7, "positive")
            })
            .collect();
        app.feeds
            .insert("T0".into(), FeedBundle::new(stories, None, None));
        render_sized(&mut app, width, height);
        // An empty row turns with the wheel and opens nothing.
        let strip = app
            .hits
            .lists
            .iter()
            .find(|l| l.kind == ListKind::NewsStrip);
        assert_eq!(strip.map(|l| l.first), Some(40));
        for kind in [ListKind::NewsStrip, ListKind::Watchlist] {
            let area = app
                .hits
                .lists
                .iter()
                .find(|l| l.kind == kind)
                .expect("the column is a region")
                .area;
            assert!(area.height > 5, "{area:?}");
            // Down to the last page, then a notch up from every row.
            for _ in 0..60 {
                mouse(&mut app, MouseEventKind::ScrollDown, area.x + 2, area.y);
            }
            for y in area.top()..area.bottom() {
                render_sized(&mut app, width, height);
                for turn in [MouseEventKind::ScrollUp, MouseEventKind::ScrollDown] {
                    let moved = mouse(&mut app, turn, area.x + 2, y);
                    assert!(moved, "{kind:?} row {y} of {area:?}");
                }
            }
        }
    }
}

fn numbered(range: std::ops::Range<usize>) -> Vec<alphai::Article> {
    range
        .map(|i| {
            let mut a = article(&format!("Story number {i}."), "TSLA", 7, "positive");
            a.original.uid = format!("uid{i}");
            a
        })
        .collect()
}

/// The first story of the news column, by its number.
fn first_story(screen: &str) -> usize {
    let (x, y) = find(screen, "Story number ");
    let line: String = screen
        .lines()
        .nth(usize::from(y))
        .unwrap()
        .chars()
        .skip(usize::from(x) + "Story number ".len())
        .take_while(char::is_ascii_digit)
        .collect();
    line.parse().unwrap()
}

/// A scrolled column keeps its place while the feed changes under it, and
/// never ends in empty rows.
#[test]
fn scrolled_news_follows_its_story_and_fills_the_column() {
    for layout in [SplitLayout::Desk, SplitLayout::Overview] {
        let (mut app, _cmds) = desk_app(&LIST);
        app.split_layout = layout;
        arrive(&mut app, reading());
        let feed = |stories| FeedBundle::new(stories, None, None);
        app.feeds.insert("TSLA".into(), feed(numbered(10..50)));
        let screen = render_sized(&mut app, 160, 45);
        let (x, y) = find(&screen, "Story number 10.");
        // A flick: several turns before the next frame.
        for _ in 0..5 {
            assert!(mouse(&mut app, MouseEventKind::ScrollDown, x, y));
        }
        assert_eq!(first_story(&render_sized(&mut app, 160, 45)), 15);

        // Three new stories on top do not push the reader's one down.
        app.feeds.insert("TSLA".into(), feed(numbered(7..50)));
        assert_eq!(first_story(&render_sized(&mut app, 160, 45)), 15);

        // A flick past the end stops at a full last page, and so does a
        // window that grows there.
        for _ in 0..60 {
            mouse(&mut app, MouseEventKind::ScrollDown, x, y);
        }
        let screen = render_sized(&mut app, 160, 45);
        assert!(screen.contains("Story number 49."), "{screen}");
        let shown = screen.matches("Story number").count();
        assert!(shown > 3, "{screen}");
        let taller = render_sized(&mut app, 160, 60);
        assert!(taller.contains("Story number 49."), "{taller}");
        assert!(taller.matches("Story number").count() > shown, "{taller}");

        // Another score filter is another list, read from its top.
        press(&mut app, KeyCode::Char('+'));
        app.feeds.insert("TSLA".into(), feed(numbered(20..50)));
        assert_eq!(first_story(&render_sized(&mut app, 160, 45)), 20);
    }
}

/// Ten cards scrolled to the last one say nothing about ten table rows.
#[test]
fn the_cards_do_not_scroll_the_table() {
    let names: Vec<String> = (0..12).map(|i| format!("T{i}")).collect();
    let symbols: Vec<&str> = names.iter().map(String::as_str).collect();
    let (mut app, _cmds) = desk_app(&symbols);
    app.selected = 11;
    let screen = render_sized(&mut app, 160, 24);
    assert!(app.desk_first > 0, "{screen}");
    app.view_idx = ui::view_index(ui::ViewId::Table);
    let screen = render_sized(&mut app, 160, 24);
    assert!(screen.contains("T0 "), "{screen}");
}

#[test]
fn another_top_story_opens_at_its_beginning() {
    let (mut app, _cmds) = desk_app(&["TSLA", "AAPL"]);
    app.feeds
        .insert("TSLA".into(), FeedBundle::new(numbered(0..3), None, None));
    let story = |app: &mut App, height| {
        render_sized(app, 130, height);
        app.top_story.clone()
    };
    // Low enough for the card to have something to scroll to.
    let height = (30..60)
        .find(|h| {
            story(&mut app, *h);
            app.hits.scrolls.iter().any(|(_, s)| *s == Scroll::TopStory)
        })
        .expect("the story opens on a tall enough screen");
    let (pane, _) = *app
        .hits
        .scrolls
        .iter()
        .find(|(_, s)| *s == Scroll::TopStory)
        .unwrap();
    mouse(&mut app, MouseEventKind::ScrollDown, pane.x + 3, pane.y + 2);
    let first = story(&mut app, height);
    assert!(first.scroll > 0, "{first:?}");
    // The same story stays where it was read to, a better one does not.
    assert_eq!(story(&mut app, height).scroll, first.scroll);
    app.feeds.get_mut("TSLA").unwrap().articles[2]
        .enrichment
        .relevance_score = Some(10);
    let second = story(&mut app, height);
    assert_ne!(second.uid, first.uid);
    assert_eq!(second.scroll, 0);
}

/// Under the desk's size it already looks like the overview, so one press
/// has to get past both.
#[test]
fn the_layout_key_always_changes_the_screen() {
    for (width, stops) in [(160, 3), (100, 2)] {
        let (mut app, _cmds) = desk_app(&["TSLA", "AAPL"]);
        arrive(&mut app, reading());
        let start = render_sized(&mut app, width, 45);
        let mut last = start.clone();
        for stop in 1..=stops {
            press(&mut app, KeyCode::Char('x'));
            let screen = render_sized(&mut app, width, 45);
            let body = |s: &str| s.lines().skip(3).collect::<Vec<_>>().join("\n");
            assert_ne!(body(&screen), body(&last), "{width}: press {stop}");
            last = screen;
        }
        assert_eq!(app.split_layout, SplitLayout::Desk, "{width}");
    }
}
