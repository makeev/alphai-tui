//! The Split view's arrows on its news: the cursor, the card in the tickers'
//! column, the bar the chart marks for a story, and the ways back.

use super::desk::{click, find, mouse};
use super::overview::{LIST, arrive, overview_app, reading};
use super::*;
use crate::app::SplitLayout;
use crate::app::opened_urls;
use crate::ui::hits::ListKind;
use crossterm::event::MouseEventKind;
use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};

type Cmds = tokio::sync::mpsc::UnboundedReceiver<alphai::Cmd>;

/// The first bar of `fake_app`, and its step.
const FIRST_BAR: i64 = 1_700_000_000;
const STEP: i64 = 300;

fn story(i: usize, symbol: &str, ts: i64) -> Article {
    // From one line to three, so rows of a list differ in height.
    let middle = "and more ".repeat(i * 5 % 9);
    let mut a = article(
        &format!("Story {i}. {middle}end{i}."),
        symbol,
        7,
        "positive",
    );
    a.original.uid = format!("uid{i}");
    a.original.time_published = chrono::DateTime::from_timestamp(ts, 0)
        .unwrap()
        .to_rfc3339();
    a
}

/// The desk with `n` stories of its first ticker, one per bar, newest first.
fn app_with(n: usize, layout: SplitLayout) -> (App, Cmds) {
    let (mut app, mut cmds) = overview_app(&LIST);
    app.split_layout = layout;
    arrive(&mut app, reading());
    let stories = (0..n)
        .map(|i| story(i, "TSLA", FIRST_BAR + (29 - (i as i64 % 30)) * STEP + 60))
        .collect();
    app.feeds.insert(
        "TSLA".into(),
        FeedBundle::new(stories, None, Some("older".into())),
    );
    render_sized(&mut app, 200, 50);
    while cmds.try_recv().is_ok() {}
    (app, cmds)
}

fn at_rest(app: &App) -> bool {
    !app.split_news && !app.desk_card && app.news_selected == 0 && app.card_scroll == 0
}

#[test]
fn arrows_go_to_the_news_and_back_to_the_tickers() {
    let desk = [
        (KeyCode::Left, KeyCode::Right),
        (KeyCode::Char('h'), KeyCode::Char('l')),
    ];
    for (there, back) in desk {
        let (mut app, _cmds) = app_with(8, SplitLayout::Desk);
        // The tickers are the last column: nothing is right of them.
        press(&mut app, back);
        assert!(at_rest(&app));
        press(&mut app, there);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Up);
        assert_eq!((app.split_news, app.news_selected), (true, 1));
        assert_eq!(app.selected_symbol(), "TSLA");
        press(&mut app, there);
        assert!(app.split_news, "nothing is left of the news");
        press(&mut app, back);
        assert!(at_rest(&app));
        press(&mut app, KeyCode::Down);
        assert_eq!(app.selected_symbol(), "AAPL");
    }
    // Under the tickers either key goes across. A narrow desk is drawn as
    // the overview and follows it.
    for (layout, width) in [
        (SplitLayout::Overview, 200),
        (SplitLayout::Chart, 200),
        (SplitLayout::Desk, 110),
    ] {
        for there in [KeyCode::Left, KeyCode::Right] {
            for back in [KeyCode::Left, KeyCode::Right] {
                let (mut app, _cmds) = app_with(8, layout);
                render_sized(&mut app, width, 50);
                press(&mut app, there);
                press(&mut app, KeyCode::Down);
                assert_eq!((app.split_news, app.news_selected), (true, 1));
                assert_eq!(app.selected_symbol(), "TSLA");
                press(&mut app, back);
                assert!(at_rest(&app), "{layout:?}");
            }
        }
    }
}

/// Stories differ in height and the column is short: the one under the
/// cursor is on screen to its last word, at every size and in every place.
/// Under the tickers a story is one line, cut where the panel ends.
#[test]
fn the_story_under_the_cursor_is_always_whole() {
    for (layout, height) in [
        (SplitLayout::Desk, 24),
        (SplitLayout::Desk, 31),
        (SplitLayout::Desk, 45),
        (SplitLayout::Desk, 60),
        (SplitLayout::Overview, 45),
        (SplitLayout::Chart, 60),
    ] {
        let (mut app, _cmds) = app_with(30, layout);
        render_sized(&mut app, 200, height);
        press(&mut app, KeyCode::Left);
        let steps = std::iter::repeat_n(KeyCode::Down, 29).chain([KeyCode::Up; 29]);
        for key in [KeyCode::Null].into_iter().chain(steps) {
            press(&mut app, key);
            let screen = render_sized(&mut app, 200, height);
            let end = match layout {
                SplitLayout::Desk => format!("end{}.", app.news_selected),
                _ => format!("Story {}.", app.news_selected),
            };
            assert!(
                screen.contains(&end),
                "{layout:?} {height}: {end}\n{screen}"
            );
        }
        assert_eq!(app.news_selected, 0);
    }
}

/// The wheel may have turned the column: the cursor starts where the reader
/// is looking.
#[test]
fn the_cursor_starts_on_the_first_story_in_sight() {
    let (mut app, _cmds) = app_with(40, SplitLayout::Desk);
    for _ in 0..7 {
        app.strip.step(true);
    }
    render_sized(&mut app, 200, 45);
    press(&mut app, KeyCode::Left);
    assert_eq!(app.news_selected, 7);
}

#[test]
fn walking_the_news_is_free_and_the_last_row_loads_one_page() {
    for layout in SplitLayout::ALL {
        let (mut app, mut cmds) = app_with(6, layout);
        let mut key = |app: &mut App, code| {
            press(app, code);
            render_sized(app, 200, 50);
            app.ensure_alphai_data();
            std::iter::from_fn(|| cmds.try_recv().ok()).count()
        };
        assert_eq!(key(&mut app, KeyCode::Left), 0);
        for _ in 0..5 {
            assert_eq!(key(&mut app, KeyCode::Down), 0, "{layout:?}");
        }
        assert_eq!(key(&mut app, KeyCode::Char('v')), 0);
        assert_eq!(key(&mut app, KeyCode::Esc), 0);
        assert_eq!(app.news_selected, 5);
        assert_eq!(key(&mut app, KeyCode::Down), 1, "{layout:?}");
        // The page is on its way: the key does not ask twice.
        assert_eq!(key(&mut app, KeyCode::Down), 0, "{layout:?}");
    }
}

#[test]
fn arrivals_leave_the_cursor_on_its_story() {
    let (mut app, _cmds) = app_with(6, SplitLayout::Desk);
    app.feeds.get_mut("TSLA").unwrap().delta_cursor = Some("d0".into());
    let seen: std::collections::HashSet<String> = (0..6).map(|i| format!("uid{i}")).collect();
    app.feed_seen.insert("TSLA".into(), seen);
    let arrival = |i| vec![story(i, "TSLA", FIRST_BAR + 30 * STEP)];

    // Nobody is on the strip: it stays at its top, and the row is marked.
    delta_page(&mut app, "TSLA", arrival(70), "d1");
    assert_eq!(app.news_selected, 0);
    let screen = render_sized(&mut app, 200, 50);
    assert!(screen.contains("● Story 70."), "{screen}");

    for code in [KeyCode::Left, KeyCode::Down, KeyCode::Down] {
        press(&mut app, code);
        render_sized(&mut app, 200, 50);
    }
    let on = |app: &App| {
        app.visible_articles().unwrap()[app.news_selected]
            .original
            .uid
            .clone()
    };
    assert_eq!(on(&app), "uid1");
    delta_page(&mut app, "TSLA", arrival(71), "d2");
    assert_eq!(on(&app), "uid1");
    let screen = render_sized(&mut app, 200, 50);
    assert!(screen.contains("● Story 71."), "{screen}");
    assert!(
        !screen.contains("● Story 70."),
        "the cursor was on it:\n{screen}"
    );
}

/// Every way off the news leaves its cursor on the first row: only there
/// the head of the feed is refreshed.
#[test]
fn every_way_off_the_news_ends_on_the_first_row() {
    type Leave = fn(&mut App);
    let ways: [(&str, Leave); 9] = [
        ("right", |app| press(app, KeyCode::Right)),
        ("the layout key", |app| press(app, KeyCode::Char('x'))),
        ("another view", |app| press(app, KeyCode::Char('4'))),
        ("the next view", |app| press(app, KeyCode::Tab)),
        ("a removed ticker", |app| press(app, KeyCode::Char('d'))),
        ("a found ticker", |app| {
            press(app, KeyCode::Char('/'));
            for c in "nvda".chars() {
                press(app, KeyCode::Char(c));
            }
            press(app, KeyCode::Enter);
        }),
        ("no key", |app| {
            app.change_alphai_key(None);
            render_sized(app, 200, 50);
        }),
        ("a short terminal", |app| {
            app.split_layout = SplitLayout::Chart;
            render_sized(app, 200, 14);
        }),
        ("escape", |app| {
            press(app, KeyCode::Esc);
            press(app, KeyCode::Esc);
        }),
    ];
    for (name, leave) in ways {
        let (mut app, _cmds) = app_with(8, SplitLayout::Desk);
        press(&mut app, KeyCode::Left);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Char('v'));
        press(&mut app, KeyCode::PageDown);
        assert!(app.split_news && app.desk_card && app.news_selected == 1);
        leave(&mut app);
        assert!(at_rest(&app), "{name}");
    }

    let (mut app, mut cmds) = app_with(8, SplitLayout::Desk);
    let stale = Instant::now().checked_sub(app.alphai_ttl * 20).unwrap();
    let bundle = app.feeds.get_mut("TSLA").unwrap();
    bundle.fetched = stale;
    bundle.polled = stale;
    press(&mut app, KeyCode::Left);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Right);
    app.ensure_alphai_data();
    let head = std::iter::from_fn(|| cmds.try_recv().ok()).any(|cmd| {
        matches!(
            cmd,
            alphai::Cmd::FetchNews {
                sort: alphai::Sort::Published,
                cursor: None,
                ..
            }
        )
    });
    assert!(head, "the feed stopped refreshing its head");
}

/// Loading, failed and empty: the arrows still belong to the news, and no
/// key moves the ticker behind the reader's back.
#[test]
fn a_feed_without_rows_holds_the_arrows() {
    for layout in SplitLayout::ALL {
        for state in 0..3 {
            let (mut app, _cmds) = app_with(0, layout);
            match state {
                0 => drop(app.feeds.remove("TSLA")),
                1 => {
                    app.feeds.remove("TSLA");
                    app.alphai_errors.insert("TSLA".into(), "boom".into());
                }
                _ => {}
            }
            render_sized(&mut app, 200, 50);
            press(&mut app, KeyCode::Left);
            for code in [
                KeyCode::Down,
                KeyCode::Char('v'),
                KeyCode::Enter,
                KeyCode::PageDown,
                KeyCode::Up,
            ] {
                press(&mut app, code);
                render_sized(&mut app, 200, 50);
            }
            assert!(app.split_news && !app.desk_card && !app.article_overlay.open);
            assert_eq!(app.selected_symbol(), "TSLA");
        }
    }
}

/// The feed came back shorter, `r` for one: the cursor and the card stay on
/// a row that is there.
#[test]
fn a_shorter_feed_keeps_the_cursor_on_a_row() {
    let (mut app, _cmds) = app_with(20, SplitLayout::Desk);
    press(&mut app, KeyCode::Left);
    for _ in 0..15 {
        press(&mut app, KeyCode::Down);
    }
    press(&mut app, KeyCode::Char('v'));
    let stories = (0..3).map(|i| story(i, "TSLA", FIRST_BAR)).collect();
    app.feeds
        .insert("TSLA".into(), FeedBundle::new(stories, None, None));
    let screen = render_sized(&mut app, 200, 50);
    assert_eq!(app.news_selected, 2);
    assert!(screen.contains("Summary of Story 2."), "{screen}");
}

/// The point of the whole mode: the story, its card and its bar are on the
/// screen together, and the card follows the arrows.
#[test]
fn the_card_opens_beside_the_marked_chart() {
    let (mut app, _cmds) = app_with(6, SplitLayout::Desk);
    assert_eq!(inverted_marks(&mut app, 200, 50), 0);
    press(&mut app, KeyCode::Left);
    assert_eq!(inverted_marks(&mut app, 200, 50), 1);
    let screen = render_sized(&mut app, 200, 50);
    assert!(screen.contains(" Watchlist "), "{screen}");
    press(&mut app, KeyCode::Char('v'));
    for i in 0..3 {
        assert_eq!(inverted_marks(&mut app, 200, 50), 1, "story {i}");
        let screen = render_sized(&mut app, 200, 50);
        assert!(!screen.contains(" Watchlist "), "{screen}");
        assert!(
            screen.contains(&format!("Summary of Story {i}.")),
            "{screen}"
        );
        press(&mut app, KeyCode::Down);
    }
    // Too narrow for the desk now, so there is no card for Esc to close.
    render_sized(&mut app, 110, 50);
    assert!(app.split_news && !app.desk_card);
    // There the card opens over the screen, as in the News view.
    press(&mut app, KeyCode::Char('v'));
    let screen = render_sized(&mut app, 110, 50);
    assert!(
        app.article_overlay.open && screen.contains(" Article "),
        "{screen}"
    );
    press(&mut app, KeyCode::Esc);
    assert!(app.split_news && !app.article_overlay.open);

    // A market story has no one chart to be on.
    app.set_news_scope(NewsScope::Market);
    let rows = (0..3).map(|i| story(i, "TSLA", FIRST_BAR)).collect();
    app.feeds
        .insert(alphai::MARKET_KEY.into(), FeedBundle::new(rows, None, None));
    assert_eq!(inverted_marks(&mut app, 200, 50), 0);
    assert!(app.split_news);
}

#[test]
fn escape_steps_back_before_it_quits() {
    let (mut app, _cmds) = app_with(6, SplitLayout::Desk);
    let esc = KeyEvent::from(KeyCode::Esc);
    press(&mut app, KeyCode::Left);
    press(&mut app, KeyCode::Char('v'));
    assert!(!app.handle_key(esc));
    assert!(app.split_news && !app.desk_card);
    assert!(!app.handle_key(esc));
    assert!(at_rest(&app));
    assert!(app.handle_key(esc));
    press(&mut app, KeyCode::Left);
    assert!(app.handle_key(KeyEvent::from(KeyCode::Char('q'))));
}

/// alphai.io by default and the publisher's page on request, as the News
/// view has it: the key used to be unset on this screen.
#[test]
fn enter_opens_the_page_the_news_view_would() {
    for (news_open, host) in [(None, "alphai.io"), (Some("original"), "example.com")] {
        let (mut app, _cmds) = app_with(6, SplitLayout::Desk);
        app.config.news_open = news_open.map(Into::into);
        press(&mut app, KeyCode::Left);
        press(&mut app, KeyCode::Down);
        opened_urls();
        press(&mut app, KeyCode::Enter);
        let split = opened_urls();
        assert!(split.len() == 1 && split[0].contains(host), "{split:?}");
        app.view_idx = ui::view_index(ui::ViewId::News);
        app.split_news = false;
        press(&mut app, KeyCode::Enter);
        assert_eq!(split, opened_urls());
    }
}

#[test]
fn without_a_key_there_is_nothing_to_walk() {
    for layout in SplitLayout::ALL {
        let (mut app, _cmds) = app_with(0, layout);
        app.alphai_enabled = false;
        let screen = render_sized(&mut app, 200, 50);
        let footer = screen.lines().last().unwrap();
        assert!(
            !footer.contains("news") && footer.contains("select"),
            "{footer}"
        );
        press(&mut app, KeyCode::Left);
        assert!(at_rest(&app));
        press(&mut app, KeyCode::Enter);
        assert!(app.prompt.open, "Enter connects AlphAI");
    }
}

#[test]
fn every_footer_of_split_fits_and_names_the_way() {
    for layout in SplitLayout::ALL {
        let (mut app, _cmds) = app_with(6, layout);
        for (keys, word) in [("tickers", "news"), ("news", "tickers")] {
            for width in [110, 120, 160, 200] {
                let screen = render_sized(&mut app, width, 50);
                let hints = screen.lines().last().unwrap().trim_end();
                assert!(hints.contains(word), "{layout:?} {width}, {keys}: {hints}");
                assert!(hints.ends_with("help"), "{layout:?} {width}: {hints}");
                assert!(hints.chars().count() <= 110, "{layout:?} {width}: {hints}");
            }
            press(&mut app, KeyCode::Left);
        }
    }
}

/// A chart too narrow for its whole window goes back to the bar of an older
/// story, and to the newest bars once nobody asks.
#[test]
fn the_chart_goes_back_to_the_bar_of_an_older_story() {
    let (mut app, _cmds) = app_with(30, SplitLayout::Desk);
    let screen = render_sized(&mut app, 120, 45);
    assert!(
        screen.contains("last ") && screen.contains(" of 30"),
        "{screen}"
    );
    assert!(screen.contains("Last bar"), "{screen}");
    press(&mut app, KeyCode::Left);
    for i in 0..30 {
        assert_eq!(inverted_marks(&mut app, 120, 45), 1, "story {i}");
        press(&mut app, KeyCode::Down);
    }
    let screen = render_sized(&mut app, 120, 45);
    assert!(screen.contains("Story bar 200.00"), "{screen}");
    assert!(!screen.contains("Last bar"), "{screen}");
    // The live price is of another time and has no place on that axis.
    assert!(!screen.contains("quote"), "{screen}");
    // The News view marks through the same chart.
    app.view_idx = ui::view_index(ui::ViewId::News);
    app.split_news = false;
    app.news_selected = 29;
    let screen = render_sized(&mut app, 120, 45);
    assert!(screen.contains("Story bar 200.00"), "{screen}");

    app.view_idx = ui::view_index(ui::ViewId::Split);
    app.news_selected = 0;
    let screen = render_sized(&mut app, 120, 45);
    assert!(screen.contains("Last bar"), "{screen}");
}

/// A story from a closed market is marked on the first bar after it, and
/// the border does not pass that bar off as its own. `n` takes it all back.
#[test]
fn a_story_between_bars_is_marked_on_the_next_one() {
    let (mut app, _cmds) = app_with(1, SplitLayout::Desk);
    // A night between the tenth bar and the eleventh.
    for c in &mut app.data.get_mut("TSLA").unwrap().candles[10..] {
        c.ts += 60_000;
    }
    let night = story(0, "TSLA", FIRST_BAR + 10 * STEP + 9_000);
    app.feeds
        .insert("TSLA".into(), FeedBundle::new(vec![night], None, None));
    let screen = render_sized(&mut app, 200, 50);
    assert!(!screen.contains("on the next bar"), "{screen}");
    press(&mut app, KeyCode::Left);
    let screen = render_sized(&mut app, 200, 50);
    assert!(screen.contains("on the next bar · Story 0."), "{screen}");
    assert_eq!(inverted_marks(&mut app, 200, 50), 1);
    press(&mut app, KeyCode::Char('n'));
    assert_eq!(inverted_marks(&mut app, 200, 50), 0);
}

/// Why there is no mark reads whole at every width: the chart's switches
/// share the border with it and used to print over its end.
#[test]
fn the_reason_for_no_mark_is_never_overprinted() {
    let last = FIRST_BAR + 29 * STEP;
    for (ts, forms) in [
        (last + 3_600, ["no bar since this story yet", "no bar yet"]),
        (
            FIRST_BAR - 3_600,
            ["story is older than this chart", "older than chart"],
        ),
    ] {
        for layout in SplitLayout::ALL {
            let (mut app, _cmds) = app_with(1, layout);
            let rows = vec![story(0, "TSLA", ts)];
            app.feeds
                .insert("TSLA".into(), FeedBundle::new(rows, None, None));
            press(&mut app, KeyCode::Left);
            for width in (100..=220).step_by(3) {
                let screen = render_sized(&mut app, width, 50);
                assert!(
                    forms.iter().any(|f| screen.contains(&format!(" {f} "))),
                    "{layout:?} {width}\n{screen}"
                );
                // Under the tickers the row of the story is inverted whole.
                if app.on_desk() {
                    assert_eq!(inverted_marks(&mut app, width, 50), 0);
                }
            }
        }
    }
}

fn buffer(app: &mut App, width: u16, height: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|f| ui::draw(f, app)).unwrap();
    terminal.backend().buffer().clone()
}

/// The cursor is on the screen, on one story and on every line of it.
#[test]
fn the_cursor_is_drawn_on_its_story_alone() {
    for selection in [Color::Reset, Color::Blue] {
        for layout in SplitLayout::ALL {
            let (mut app, _cmds) = app_with(6, layout);
            app.theme.selection = selection;
            let lit = |app: &mut App, i: usize| {
                let screen = render_sized(app, 200, 50);
                let text = format!("Story {i}.");
                // The border of the chart, above the list in one layout,
                // names a story too.
                let list = screen.lines().position(|l| l.contains(" News ")).unwrap();
                let list: String = screen.split_inclusive('\n').skip(list).collect();
                let (x, y) = find(&list, &text);
                let y = y + (screen.lines().count() - list.lines().count()) as u16;
                let buf = buffer(app, 200, 50);
                let cell = &buf[(x, y)];
                match layout {
                    SplitLayout::Desk => buf[(x - 1, y)].symbol() == "▌",
                    _ if selection == Color::Reset => cell.modifier.contains(Modifier::REVERSED),
                    _ => cell.bg == selection,
                }
            };
            assert!((0..6).all(|i| !lit(&mut app, i)), "{selection} {layout:?}");
            press(&mut app, KeyCode::Left);
            press(&mut app, KeyCode::Down);
            let on: Vec<_> = (0..6).filter(|&i| lit(&mut app, i)).collect();
            assert_eq!(on, [1], "{selection} {layout:?}");
        }
    }
}

/// The mark is over the bar of the story and not a column aside: that bar
/// is given a wick nothing else in the window has.
#[test]
fn the_mark_is_over_the_bar_of_the_story() {
    for i in [0, 3, 12, 29] {
        for width in [120, 160, 200] {
            let (mut app, _cmds) = app_with(30, SplitLayout::Desk);
            app.show_sma = false;
            let bar = &mut app.data.get_mut("TSLA").unwrap().candles[29 - i];
            bar.high += 40.0;
            press(&mut app, KeyCode::Left);
            for _ in 0..i {
                press(&mut app, KeyCode::Down);
            }
            let buf = buffer(&mut app, width, 45);
            let area = buf.area;
            let marks: Vec<_> = (0..area.height)
                .flat_map(|y| (0..area.width).map(move |x| (x, y)))
                .filter(|&at| {
                    buf[at].symbol() == "▲" && buf[at].modifier.contains(Modifier::REVERSED)
                })
                .collect();
            let [(x, y)] = marks[..] else {
                panic!("story {i} at {width}: {marks:?}")
            };
            for down in 1..5 {
                let under = buf[(x, y + down)].symbol();
                assert!(
                    ["│", "╷", "┃"].contains(&under),
                    "{i} at {width}: {under:?}"
                );
            }
        }
    }
}

/// Everything on the panes is of the window the chart went back to: the
/// scale, the time axis and the RSI figure, not only the title.
#[test]
fn an_older_window_is_drawn_to_its_own_scale_and_time() {
    let (mut app, _cmds) = app_with(30, SplitLayout::Desk);
    app.range = Range::D5;
    // The last ten bars are of the next day and fall, so the dates and the
    // RSI of the window before them differ.
    for (i, c) in app.data.get_mut("TSLA").unwrap().candles[20..]
        .iter_mut()
        .enumerate()
    {
        let close = 205.0 - 4.0 * i as f64;
        c.ts += 86_400;
        (c.open, c.close, c.high, c.low) = (close + 1.0, close, close + 1.5, close - 0.5);
    }
    let lowest = |screen: &str| {
        screen
            .lines()
            .filter_map(|l| {
                l.strip_prefix('│')?
                    .split_whitespace()
                    .next()?
                    .parse::<f64>()
                    .ok()
            })
            .filter(|v| *v > 50.0 && *v != 100.0)
            .fold(f64::MAX, f64::min)
    };
    let rest = render_sized(&mut app, 120, 45);
    assert!(
        lowest(&rest) < 100.0 && !rest.contains("RSI(14) 100.0"),
        "{rest}"
    );
    press(&mut app, KeyCode::Left);
    for _ in 0..29 {
        press(&mut app, KeyCode::Down);
    }
    let back = render_sized(&mut app, 120, 45);
    assert!(back.contains("Story bar"), "{back}");
    assert!(lowest(&back) > 195.0, "{back}");
    assert!(back.contains("RSI(14) 100.0"), "{back}");
    let days = |s: &str| (s.contains(" 14 Nov "), s.contains(" 15 Nov "));
    assert!(days(&rest).1, "{rest}");
    assert_eq!(days(&back), (true, false), "{back}");
}

/// The way back to a story just off the edge can be enough for every bar.
/// There is nothing to count then.
#[test]
fn a_window_with_every_bar_does_not_count_them() {
    let mut whole = 0;
    for width in 120..=200 {
        let (mut app, _cmds) = app_with(30, SplitLayout::Desk);
        let rest = render_sized(&mut app, width, 45);
        press(&mut app, KeyCode::Left);
        for _ in 0..29 {
            press(&mut app, KeyCode::Down);
        }
        let screen = render_sized(&mut app, width, 45);
        assert!(!screen.contains("bars 1-30 of 30"), "{width}\n{screen}");
        whole += usize::from(rest.contains("last ") && !screen.contains(" of 30"));
    }
    assert!(whole > 0, "no width had a story just off the edge");
}

/// In News the cursor is always on some row. `n` is the way back from the
/// bar of an old one.
#[test]
fn the_news_view_can_leave_the_bar_of_an_old_story() {
    let (mut app, _cmds) = app_with(1, SplitLayout::Desk);
    let rows = vec![story(0, "TSLA", FIRST_BAR + 60)];
    app.feeds
        .insert("TSLA".into(), FeedBundle::new(rows, None, None));
    app.view_idx = ui::view_index(ui::ViewId::News);
    app.news_layout = NewsLayout::Chart;
    let screen = render_sized(&mut app, 120, 45);
    assert!(screen.contains("Story bar 200.00"), "{screen}");
    press(&mut app, KeyCode::Char('n'));
    let screen = render_sized(&mut app, 120, 45);
    assert!(
        screen.contains("Last bar") && screen.contains("quote"),
        "{screen}"
    );
    // Where the view has no chart the key has nothing to do.
    app.news_layout = NewsLayout::Stacked;
    press(&mut app, KeyCode::Char('n'));
    assert!(!app.show_news_markers);
}

/// The list moves under the pointer to show a clicked story whole: the
/// second half of a double click on its last line still opens that story.
/// Neither half closes a card that is open.
#[test]
fn a_double_click_opens_the_story_it_started_on() {
    let mut moved = 0;
    for height in 24..=50 {
        for open in [false, true] {
            let (mut app, _cmds) = app_with(30, SplitLayout::Desk);
            if open {
                press(&mut app, KeyCode::Left);
                press(&mut app, KeyCode::Char('v'));
            }
            let screen = render_sized(&mut app, 200, height);
            let (x, _) = find(&screen, " News ");
            let story_at = |app: &App, y| match app.hits.list_at((x, y).into()) {
                Some((ListKind::NewsStrip, row)) if row < 30 => Some(row),
                _ => None,
            };
            let (y, row) = (0..height)
                .rev()
                .find_map(|y| Some((y, story_at(&app, y)?)))
                .unwrap();
            click(&mut app, x, y);
            render_sized(&mut app, 200, height);
            assert_eq!((app.news_selected, app.desk_card), (row, open));
            moved += usize::from(story_at(&app, y) != Some(row));
            click(&mut app, x, y);
            render_sized(&mut app, 200, height);
            assert_eq!((app.news_selected, app.desk_card), (row, true), "{height}");
        }
    }
    assert!(moved > 0, "the list never moved under the pointer");
}

#[test]
fn the_wheel_scrolls_the_card_and_the_next_story_starts_at_its_top() {
    let (mut app, _cmds) = app_with(6, SplitLayout::Desk);
    press(&mut app, KeyCode::Left);
    press(&mut app, KeyCode::Char('v'));
    let screen = render_sized(&mut app, 200, 24);
    let (x, y) = find(&screen, "Summary of Story 0.");
    mouse(&mut app, MouseEventKind::ScrollDown, x, y);
    let scrolled = app.card_scroll;
    assert!(scrolled > 0, "the wheel over the card did nothing");
    render_sized(&mut app, 200, 24);
    assert_eq!((app.card_scroll, app.news_selected), (scrolled, 0));
    press(&mut app, KeyCode::Down);
    assert_eq!(app.card_scroll, 0);
}

/// The border of the news offers the next page to whoever walks it.
#[test]
fn older_stories_are_offered_under_the_cursor() {
    for layout in SplitLayout::ALL {
        let (mut app, _cmds) = app_with(6, layout);
        let offer = "load older articles";
        assert!(!render_sized(&mut app, 200, 50).contains(offer));
        press(&mut app, KeyCode::Left);
        assert!(
            render_sized(&mut app, 200, 50).contains(offer),
            "{layout:?}"
        );
    }
}
